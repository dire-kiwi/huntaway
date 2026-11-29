//! A task's changes: what they're compared with ([`changes_base`], its start ref) and its diff
//! (apps/server/src/git/worktree/changes.ts; inventory 04, section 2.7).

use huntaway_store::rows::json::{StartFrom, WorktreeState};
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

use crate::board::Reads;
use crate::git::{Git, GitFailed};
use crate::paths::{split_nul, truncate};
use crate::wire::DiffResult;
use crate::worktree::stacks::task_base;
use crate::worktree::upstream::compare_ref;

/// Where a task that started from elsewhere (`start_from`) started, kept in its repository so its changes can be told
/// from what it started on whatever happens to that (a branch deleted once merged, say): the commit its branch was
/// made at, moved on to the branch it's stacked on as the task takes in more of that (see [`changes_base`]). It goes
/// with the task.
pub fn start_ref(task: &str) -> String {
    format!("refs/huntaway/start/{task}")
}

/// Drop a deleted task's start ref from `repo`, if it has one.
pub async fn forget_start(g: &Git, repo: &str, task: &str) {
    let _ = g.run(repo, &["update-ref", "-d", &start_ref(task)]).await;
}

/// `git merge-base a b` in `dir`, if it has one.
pub(crate) async fn merge_base(g: &Git, dir: &str, a: &str, b: &str) -> Option<String> {
    let o = g.run(dir, &["merge-base", a, b]).await.ok()?;
    o.ok.then(|| o.stdout.trim().to_owned())
}

/// Move `task`'s start ref on to as much of the branch it's stacked on as its work at `head` in `dir` has taken in
/// (that branch may have more since), while that branch is there, so what it took in of it later isn't counted as its
/// own either, even once it's gone. Only forward, with the old value checked.
pub async fn keep_start(g: &Git, dir: &str, task: &TaskRow, head: &str) {
    let kept = start_ref(&task.id);
    let (Some(at), Some(b)) = (g.commit(dir, &kept).await, task.base_branch.as_deref()) else {
        return;
    };
    let tip = compare_ref(g, dir, b).await;
    let Some(taken) = merge_base(g, dir, &tip, head).await else {
        return;
    };
    if taken != at && g.is_ancestor(dir, &at, &taken).await {
        let _ = g.run(dir, &["update-ref", &kept, &taken, &at]).await;
    }
}

/// A task's base branch and where its own work starts (None when not known).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangesBase {
    pub base: Option<String>,
    pub start: Option<String>,
}

/// [`changes_base`] for the task's work at `head` in `dir` (its worktree's HEAD, or its branch when it has no
/// worktree).
pub async fn changes_base_at(
    g: &Git,
    get: &Reads,
    dir: &str,
    task: &TaskRow,
    project: Option<&ProjectRow>,
    head: &str,
) -> ChangesBase {
    let base = task_base(get, task, project.and_then(|p| p.base_branch.as_deref()));
    let mut from: Vec<String> = Vec::new();
    // The task may have started from the base branch's upstream.
    if let Some(b) = &base {
        from.push(compare_ref(g, dir, b).await);
    }
    match &task.start_from {
        Some(StartFrom::Task { .. }) => {
            if let Some(own) = &task.base_branch
                && Some(own) != base.as_ref()
            {
                from.push(compare_ref(g, dir, own).await);
            }
        }
        Some(StartFrom::Commit { commit }) => from.push(commit.clone()),
        _ => {}
    }
    if task.start_from.is_some() {
        let kept = start_ref(&task.id);
        keep_start(g, dir, task, head).await;
        if g.commit(dir, &kept).await.is_some() {
            from.push(kept);
        }
    }
    let mut start: Option<String> = None;
    for rev in &from {
        let Some(mb) = merge_base(g, dir, rev, head).await else {
            continue;
        };
        if let Some(s) = &start
            && !g.is_ancestor(dir, s, &mb).await
        {
            continue;
        }
        start = Some(mb);
    }
    ChangesBase { base, start }
}

/// The base branch a task's changes are compared with ([`task_base`]), and where its work starts (only known in the
/// task's own worktree): its merge base with the base branch or, when it started from somewhere else that's later,
/// that. That's where it started ([`start_ref`]) or a commit it started from that the base branch doesn't have, or the
/// branch of the task it's stacked on once that's merged, until it's brought up to date with where that went.
pub async fn changes_base(
    g: &Git,
    get: &Reads,
    dir: &str,
    task: &TaskRow,
    project: Option<&ProjectRow>,
) -> ChangesBase {
    if task.worktree_state != WorktreeState::Ready {
        return ChangesBase {
            base: task_base(get, task, project.and_then(|p| p.base_branch.as_deref())),
            start: None,
        };
    }
    changes_base_at(g, get, dir, task, project, "HEAD").await
}

/// What a review or a summary compares a task's work with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkScope {
    /// The ref to diff against: its base branch (that or its upstream), or where its own work starts.
    pub r#ref: Option<String>,
    /// The start is later than where the branch left its base, so its pull request's diff has more than its own work.
    pub own_start: bool,
}

/// What a review or a summary of a task's work in its worktree `dir` compares it with: its base branch (that or its
/// upstream, see [`compare_ref`]) or, for a task started from somewhere else (a commit its base branch doesn't have, a
/// task stacked on that's merged since), the commit where the Changes tab has its work start.
pub async fn work_scope(
    g: &Git,
    get: &Reads,
    dir: &str,
    task: &TaskRow,
    project: Option<&ProjectRow>,
) -> WorkScope {
    let b = task_base(get, task, project.and_then(|p| p.base_branch.as_deref()));
    let base = match &b {
        Some(b) => Some(compare_ref(g, dir, b).await),
        None => None,
    };
    let plain = WorkScope {
        r#ref: base.clone(),
        own_start: false,
    };
    if task.start_from.is_none() {
        return plain;
    }
    let Some(start) = changes_base(g, get, dir, task, project).await.start else {
        return plain;
    };
    let left = match &base {
        Some(base) => merge_base(g, dir, base, "HEAD").await,
        None => None,
    };
    WorkScope {
        own_start: left.as_deref() != Some(start.as_str()),
        r#ref: Some(start),
    }
}

const PATCH_LIMIT: usize = 2_000_000;
const DIFF: &[&str] = &["diff", "--no-color", "--no-ext-diff"];
const PATCH: &[&str] = &[
    "diff",
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

fn args<'a>(head: &[&'a str], rest: &[&'a str]) -> Vec<&'a str> {
    head.iter().chain(rest).copied().collect()
}

/// Where `dir` is in its repository: the top, and whether it is a folder below that. HE-96: a project whose folder is
/// only part of its repository has its changes in that folder alone, with paths from the top, as the Code tab has
/// them.
async fn place_of(g: &Git, dir: &str) -> Result<(String, Vec<&'static str>), GitFailed> {
    let o = g
        .run(dir, &["rev-parse", "--show-toplevel", "--show-prefix"])
        .await?;
    // Not in a working tree (a bare repository): `dir` as the top, nothing limited.
    let mut parts = if o.ok {
        o.stdout.split('\n').map(str::to_owned).collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    parts.resize(2, String::new());
    let top = if o.ok {
        parts[0].clone()
    } else {
        dir.to_owned()
    };
    let scope = if !parts[1].is_empty() {
        vec!["--", "."]
    } else {
        vec![]
    };
    Ok((top, scope))
}

/// How many new files' contents a task's diff has (they're diffed one by one); `untracked` names them all.
const UNTRACKED_DIFFS: usize = 50;

/// A diff of the changes in `dir`, the task's worktree or the project's folder, uncommitted and untracked ones too.
pub async fn dir_diff(
    g: &Git,
    get: &Reads,
    dir: &str,
    task: &TaskRow,
    project: Option<&ProjectRow>,
) -> Result<DiffResult, GitFailed> {
    let ChangesBase { base, start } = changes_base(g, get, dir, task, project).await;
    let from = start.clone().unwrap_or_else(|| "HEAD".into());
    let (top, scope) = place_of(g, dir).await?;
    // Marking untracked files intent-to-add would change the index; they're diffed one by one instead.
    let mut stat_args = args(DIFF, &["--stat=200", &from]);
    stat_args.extend(&scope);
    let stat = g.run(dir, &stat_args).await?.stdout;
    let mut patch_args = args(PATCH, &[&from]);
    patch_args.extend(&scope);
    let patch = g.run(dir, &patch_args).await?.stdout;
    // NUL-separated, so names git would quote (not ASCII, or with a newline) come as they are, and after `--`, so a
    // name starting with `-` isn't taken for an option. From the top, as the diff's are, and diffed from there.
    let listed = g
        .ok(
            dir,
            &[
                "ls-files",
                "-z",
                "--others",
                "--exclude-standard",
                "--full-name",
            ],
        )
        .await?;
    let untracked: Vec<String> = split_nul(&listed)
        .into_iter()
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect();
    let mut untracked_patch = String::new();
    for f in untracked.iter().take(UNTRACKED_DIFFS) {
        // It exits 1 when the files differ, which they do.
        let a = args(PATCH, &["--no-index", "--", "/dev/null", f]);
        untracked_patch.push_str(&g.run(&top, &a).await?.stdout);
    }
    let commits = match &start {
        Some(s) => {
            g.run(dir, &["log", "--oneline", &format!("{s}..HEAD")])
                .await?
                .stdout
        }
        None => String::new(),
    };
    Ok(DiffResult {
        available: true,
        dir: Some(dir.to_owned()),
        base: Some(base),
        merge_base: Some(start),
        commits: Some(commits),
        stat: Some(stat),
        patch: Some(truncate(&(patch + &untracked_patch), PATCH_LIMIT)),
        untracked: Some(untracked),
        ..Default::default()
    })
}

/// The committed work on a task's branch with no worktree, from where it left its base branch.
pub async fn branch_diff(
    g: &Git,
    get: &Reads,
    repo: &str,
    task: &TaskRow,
    project: Option<&ProjectRow>,
) -> Result<DiffResult, GitFailed> {
    let branch = match task.branch.as_deref() {
        None | Some("") => {
            return Ok(DiffResult::unavailable(
                "the task has no worktree or branch",
            ));
        }
        Some(b) => b,
    };
    let head = format!("refs/heads/{branch}");
    if !g
        .run(repo, &["rev-parse", "--verify", "--quiet", &head])
        .await?
        .ok
    {
        return Ok(DiffResult::unavailable(format!(
            "the task has no worktree, and its branch {branch} is gone"
        )));
    }
    let ChangesBase { base, start } = changes_base_at(g, get, repo, task, project, &head).await;
    let from = start.clone().unwrap_or_else(|| head.clone());
    let stat = g
        .run(repo, &args(DIFF, &["--stat=200", &from, &head]))
        .await?
        .stdout;
    let patch = g.run(repo, &args(PATCH, &[&from, &head])).await?.stdout;
    let commits = match &start {
        Some(s) => {
            g.run(repo, &["log", "--oneline", &format!("{s}..{head}")])
                .await?
                .stdout
        }
        None => String::new(),
    };
    Ok(DiffResult {
        available: true,
        dir: Some(repo.to_owned()),
        base: Some(base),
        merge_base: Some(start),
        commits: Some(commits),
        stat: Some(stat),
        patch: Some(truncate(&patch, PATCH_LIMIT)),
        untracked: Some(Vec::new()),
        branch: Some(branch.to_owned()),
        ..Default::default()
    })
}

//! Merging and restacking: merge.ts, mergeApproval.ts, restack.ts.

use serde::Deserialize;

/// Other tasks wait to merge while this one does, so a merge that turns out to need changes steps out of the queue.
pub const STEP_OUT: &str = concat!(
    "Tasks queued to merge after this one wait while you merge it. Bringing the branch up to date, resolving ",
    "simple conflicts, waiting for checks and re-running flaky ones are part of merging. But if the merge needs changes to this task's ",
    "work (checks that fail because of it, review comments to address, conflicts that need more than a simple resolution), step out of ",
    "the merge queue first so the next task can merge meanwhile: call `update_task` to set this task's status to `in_progress`, with ",
    "`remerge` true. Then make the changes, check them, commit and push, and end your turn without merging: the board puts the task ",
    "back at the end of the merge queue and asks you to merge again when its turn comes."
);

/// How the agent says it's merged, unless the project's workflow moves the task to Done.
pub const MERGE_DONE: &str =
    "Once it is merged, call `update_task` to set this task's status to `done`.";

fn into(base: Option<&str>, none: &str) -> String {
    match base {
        Some(b) => format!("`{b}`"),
        None => none.to_string(),
    }
}

/// "Merge branch `x` into `main`", or into the base branch when it is not known.
pub fn merge_what_into(branch: Option<&str>, base: Option<&str>) -> String {
    let into = into(base, "the base branch");
    match branch {
        Some(b) => format!("Merge branch `{b}` into {into}"),
        None => format!("Merge this task's work into {into}"),
    }
}

/// What a merge request is made of.
#[derive(Clone, Debug, Deserialize)]
pub struct MergeRequestFacts {
    /// The user approved the merge (it waited for their approval).
    pub approved: bool,
    /// `merge_what_into`.
    pub what: String,
    /// What `merge_into_*` or `stacked_*` say of where it merges, or "".
    pub stacked: String,
    /// The workflow's Ready for merge prompt, the project's merge prompt, or `DEFAULT_MERGE`.
    pub instructions: String,
    /// `workflow_merge_finish`, or `MERGE_DONE`.
    pub merged: String,
}

/// The request to merge, when the task's turn in the merge queue comes.
pub fn merge_request(t: &MergeRequestFacts) -> String {
    format!(
        concat!(
            "The user moved this task to \"Ready for merge\".{} {}.{}\n\n{}\n\nIf you can't merge, call `request_user_input` ",
            "explaining why. {}\n\n{}"
        ),
        if t.approved {
            " The user approved the merge."
        } else {
            ""
        },
        t.what,
        t.stacked,
        t.instructions,
        t.merged,
        STEP_OUT
    )
}

/// A level of a stack merging as one run, with `above` levels still to merge after it.
pub fn merge_stack_run(above: i64) -> String {
    format!(
        concat!(
            " The user is merging this task's whole stack at once: {} above it ",
            "merge{} right after this one, and nothing else merges in between, so don't wait on anything that isn't needed ",
            "for this merge. If you step out of the merge queue, they wait for this task and the rest of the queue goes ahead of them."
        ),
        if above == 1 {
            "the level".to_string()
        } else {
            format!("the {above} levels")
        },
        if above == 1 { "s" } else { "" }
    )
}

/// A task as `merge_incoming` lists it: "WEB-3 (Fix it, in review)".
pub fn merge_listed(key: &str, title: &str, status: &str) -> String {
    format!("{key} ({title}, {})", status.replace('_', " "))
}

/// Tasks that merge into this one's branch and aren't done yet, each `merge_listed`.
pub fn merge_incoming<S: AsRef<str>>(listed: &[S]) -> String {
    let listed: Vec<&str> = listed.iter().map(AsRef::as_ref).collect();
    format!(
        concat!(
            " Other tasks merge into this one's branch, and some of them aren't done yet: {}. Ask the user (with `request_user_input`) ",
            "whether to merge without them before you merge: if you do, they go where this task goes. Bring the branch up to date first (pull it if ",
            "it's on the remote, where their pull requests may have been merged)."
        ),
        listed.join("; ")
    )
}

/// Tasks were merged into this one's branch, and all of them are done.
pub const MERGE_MERGED_INTO: &str = " Other tasks were merged into this one's branch: bring it up to date first (pull it if it's on the remote, where their pull requests were merged).";

/// A branch that may still have the commits of a task it built on that was closed without being merged.
#[derive(Clone, Debug, Deserialize)]
pub struct MergeCarries {
    /// That task's key (None once deleted).
    pub key: Option<String>,
    /// Where this task's own work starts.
    pub commit: Option<String>,
    /// Where it merges.
    pub base: Option<String>,
    pub branch: String,
}

/// Its branch may still have the commits of a task it built on that was closed without being merged.
pub fn merge_carries(t: &MergeCarries) -> String {
    let who = t
        .key
        .as_deref()
        .unwrap_or("a task that was deleted without being merged");
    let commit = t.commit.as_deref().filter(|c| !c.is_empty());
    let from = commit
        .map(|c| format!(", before commit `{c}` (where this task's own work starts)"))
        .unwrap_or_default();
    let onto = t.base.as_deref().unwrap_or("<base branch>");
    let end = match commit {
        Some(c) => format!(" (`git rebase --onto {onto} {c}`, then force-push the branch)."),
        None => ", rebasing them out of the branch.".to_string(),
    };
    format!(
        concat!(
            " This task's branch started on top of {who}'s, which was closed without being merged, so it may still have {who}'s commits ",
            "(and those of tasks merged into it){from}: check with `git log {onto}..{branch}`. If it does, before merging ask the user ",
            "(with `request_user_input`, unless they've already said in this conversation) whether to keep them or leave them out{end}"
        ),
        who = who,
        from = from,
        onto = onto,
        branch = t.branch,
        end = end
    )
}

/// It merges into `them`, which is merged already: into `base`, where that went.
pub fn merge_into_merged(them: &str, base: Option<&str>) -> String {
    let shown = into(base, "its base branch");
    format!(
        concat!(
            " This task merges into {them}, which is merged already, so merge it into {shown}, where {them} went: if its pull request ",
            "targets {them}'s branch, change its base to {shown} first, and bring the branch up to date with {shown} (rebasing it onto {shown} ",
            "without {them}'s commits if they were squashed or rebased)."
        ),
        them = them,
        shown = shown
    )
}

/// It merges into `them`, which is open, on its branch.
pub fn merge_into_open(them: &str, title: &str, status: &str, branch: &str) -> String {
    format!(
        concat!(
            " This task merges into {them} (\"{title}\", {status}): its work goes onto {them}'s branch `{branch}`, ",
            "to reach the project's base branch with {them}'s merge. If its pull request targets another branch, change its base to `{branch}` first."
        ),
        them = them,
        title = title,
        status = status.replace('_', " "),
        branch = branch
    )
}

/// A stack level whose branch the board (or GitHub, `github_stack`) restacked onto `base` once `them` was merged.
pub fn stacked_restacked(them: &str, base: &str, github_stack: bool) -> String {
    format!(
        " This task landed after {them}, which is merged: its branch was restacked onto `{base}`{}, and its pull request targets that now (change its base if it doesn't).",
        if github_stack {
            " (by GitHub: its pull request is in a stack there, so merge it with pr_merge, which uses GitHub's merge-async API for that)"
        } else {
            ""
        }
    )
}

/// A stack level on `them`'s branch `branch`, which is merged already: into `base`, where that went.
pub fn stacked_on_merged(them: &str, base: Option<&str>, branch: &str) -> String {
    let shown = into(base, "its base branch");
    format!(
        concat!(
            " This task lands after {them}, which is merged already, so merge it into {shown} instead of {them}'s branch `{branch}`: ",
            "if its pull request still targets `{branch}`, change its base to {shown} first, and bring the branch up to date with ",
            "{shown} (rebasing it onto {shown} without {them}'s commits if they were squashed or rebased)."
        ),
        them = them,
        shown = shown,
        branch = branch
    )
}

/// A task started from pull request `number`'s branch `branch`.
pub fn stacked_on_pull_request(number: i64, branch: &str) -> String {
    format!(
        concat!(
            " This task started from pull request #{number}'s branch `{branch}`. If that pull request is merged by now, merge this one ",
            "into where it went instead, changing this task's pull request's base first and bringing its branch up to date."
        ),
        number = number,
        branch = branch
    )
}

/// Ask the agent to summarise what its merge would bring in, without merging. `what`: "branch `x` into `main`".
pub fn merge_summary_request(what: &str) -> String {
    format!(
        concat!(
            "The user moved this task to \"Ready for merge\", and approves each merge before it happens. Summarize what will be merged ",
            "({}): what changes, what it fixes or adds, how it was checked, anything left out or still uncertain, and the pull ",
            "request if it has one. If there's work the merge would include that isn't committed or pushed yet, commit and push it first, ",
            "so the summary covers what will be merged.\n\nDo not merge yet: merging is disabled until the user approves. End your turn ",
            "with the summary, and the board asks the user to approve or deny the merge. Once they approve it, you're asked to merge."
        ),
        what
    )
}

/// What `merge_summary_request` says is merged.
pub fn merge_what(branch: Option<&str>, base: Option<&str>) -> String {
    let into = into(base, "the base branch");
    match branch {
        Some(b) => format!("branch `{b}` into {into}"),
        None => format!("this task's work into {into}"),
    }
}

/// Why a merge is refused while the user's approval is pending.
pub const MERGE_AWAITS_APPROVAL: &str = concat!(
    "Merging is disabled: the user hasn't approved this merge yet. Don't merge: summarize what will be merged and end your turn, ",
    "and the board asks the user to approve it. Once they do, you're asked to merge."
);

/// Why a merge is refused in a project whose merges need the user's approval, before it was asked.
pub const MERGE_NEEDS_APPROVAL: &str = concat!(
    "Merging is disabled: merges in this project need the user's approval, and it hasn't been given. The user approves a merge ",
    "after the task is moved to \"Ready for merge\" (with update_task, when you're asked to merge it) and its agent has summarized ",
    "what will be merged."
);

/// A stack level whose branch the board couldn't restack.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestackFacts {
    /// The key of the task it lands after, or "The task this one lands after" once that is gone.
    pub them: String,
    /// Where it goes now.
    pub onto: String,
    pub branch: String,
    /// Why the board could not.
    pub conflict: String,
    /// Where this task's own work starts (`refs/huntaway/start/<task id>`).
    pub start_ref: String,
    /// Its pull request is in a stack on GitHub.
    pub github_stack: bool,
}

/// What a stack level's agent is asked when the board could not restack its branch itself (restack.ts).
pub fn restack(t: &RestackFacts) -> String {
    let base = if t.github_stack {
        "Its pull request is in a stack on GitHub, which changes its base itself (and refuses to have it changed).".to_string()
    } else {
        format!("If it has a pull request, change its base to `{}`.", t.onto)
    };
    format!(
        concat!(
            "{them}, which this task lands after, was merged, so this task now goes to `{onto}`. The board couldn't restack its ",
            "branch `{branch}` onto `{onto}` itself: {conflict}. Do it yourself: fetch, rebase this task's own commits onto ",
            "`{onto}` (as it is on the remote), without {them}'s (`git rebase --onto <{onto}> {start}`: `{start}` ",
            "is where this task's own work starts), resolve any conflicts, check the work, then push the branch with ",
            "`git push --force-with-lease`. {base} Don't merge it."
        ),
        them = t.them,
        onto = t.onto,
        branch = t.branch,
        conflict = t.conflict,
        start = t.start_ref,
        base = base
    )
}

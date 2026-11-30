//! What an ordinary task in a project is told: codeTask.ts, and setNote.ts (HE-118).

use serde::Deserialize;

use super::common::{BOARD_TOOLS, ask_and_finish};

/// Where a task with its own branch opens its pull request: the remote it pushes to, and the GitHub repository.
#[derive(Clone, Debug, Deserialize)]
pub struct Github {
    pub remote: String,
    /// `OWNER/REPO`.
    pub repo: String,
}

/// Where a task starts from (the contracts' `StartFrom`): only its `type` is read here.
#[derive(Clone, Debug, Deserialize)]
pub struct StartFrom {
    #[serde(rename = "type")]
    pub kind: String,
}

/// The project a code task is in.
#[derive(Clone, Debug, Deserialize)]
pub struct CodeProject {
    pub name: String,
    pub repo_path: String,
    pub base_branch: Option<String>,
}

/// The task a task merges into, while that is not done.
#[derive(Clone, Debug, Deserialize)]
pub struct Target {
    pub number: i64,
    pub title: String,
    pub branch: Option<String>,
}

/// A task's place in its stack, and the stack's own thread.
#[derive(Clone, Debug, Deserialize)]
pub struct StackLevel {
    pub title: String,
    pub level: i64,
    pub levels: i64,
    /// The stack thread's key, e.g. `HE-12`.
    pub thread: String,
}

/// An ordinary task in a project.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeTaskFacts {
    /// Its project's key (`T` with none).
    pub key: String,
    pub number: i64,
    pub title: String,
    pub project: Option<CodeProject>,
    /// Whether it opens a pull request, as its project's settings say (always, with no project).
    pub pull_requests: bool,
    #[serde(rename = "worktree_path")]
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    #[serde(rename = "base_branch")]
    pub base_branch: Option<String>,
    #[serde(rename = "start_from")]
    pub start_from: Option<StartFrom>,
    #[serde(rename = "merges_into")]
    pub merges_into: Option<String>,
    #[serde(rename = "github_stack")]
    pub github_stack: Option<i64>,
    pub target: Option<Target>,
    pub github: Option<Github>,
    pub gh_tools: bool,
    pub board_pr: bool,
    #[serde(default)]
    pub stack: Option<StackLevel>,
    #[serde(default)]
    pub set: Option<SetBrief>,
}

/// HE-105: what a stack's level is told: stack management is its stack thread's.
pub fn stack_note(st: &StackLevel) -> String {
    format!(
        concat!(
            "\n\nThis task is level {level} of {levels} of a stack (\"{title}\"), whose own thread, {thread}, manages the ",
            "stack as a whole. Refer any stack management to it: restacking or rebasing this branch onto the level below, rebasing ",
            "or pushing other levels' branches, changing pull requests' bases or GitHub's stack, or getting the levels to agree. ",
            "Ask it with `send_to_task` (task {thread}), saying what you need and why, rather than doing it yourself or ",
            "coordinating with the other levels' agents, and carry on with this level's own work on this branch meanwhile. If the ",
            "board itself asks you to restack this branch, do what it asks."
        ),
        level = st.level,
        levels = st.levels,
        title = st.title,
        thread = st.thread
    )
}

/// What an ordinary task in a project is told (codeTask.ts).
pub fn code_task(t: &CodeTaskFacts) -> String {
    let p = t.project.as_ref();
    let key = &t.key;
    let prs = t.pull_requests;
    let gh = if prs { t.github.as_ref() } else { None };
    let mut s = format!(
        "You are an agent working on task {key}-{} (\"{}\") on the Huntaway board.",
        t.number, t.title
    );
    if let Some(p) = p {
        s += &format!(" Project: {} (repository {}).", p.name, p.repo_path);
    }
    if let (Some(wt), Some(branch)) = (&t.worktree_path, &t.branch) {
        let from = t
            .base_branch
            .as_ref()
            .map(|b| format!(" (branched from `{b}`)"))
            .unwrap_or_default();
        let dont = if gh.is_some() && !t.board_pr {
            "merge or switch branches"
        } else {
            "push, merge, or switch branches"
        };
        s += &format!(
            concat!(
                "\n\nYou are in a dedicated git worktree at {} on branch `{}`{}. Make all changes here. ",
                "When you complete a meaningful unit of work, commit it to this branch with a clear message. ",
                "Do not {} unless asked."
            ),
            wt, branch, from, dont
        );
    }
    if let Some(sf) = &t.start_from
        && (sf.kind == "task" || sf.kind == "pull_request")
        && let (Some(base), Some(_)) = (&t.base_branch, &t.branch)
    {
        let task = sf.kind == "task";
        let on = if task {
            "another task"
        } else {
            "a pull request"
        };
        s += &format!(
            concat!(
                " This task starts from {}: `{}` is that {}'s branch, so your work is compared with it and your pull request ",
                "targets it, and its own changes aren't yours to review or redo."
            ),
            on,
            base,
            if task { "task" } else { "pull request" }
        );
        if task && t.merges_into.is_none() {
            s += if t.github_stack.is_some() {
                concat!(
                    " It lands after that task, on its own, and your pull request is in a stack on GitHub with that task's (GitHub's stacked ",
                    "pull requests): once that task is merged, GitHub rebases this branch's own commits onto where that went, force-pushes ",
                    "the branch and changes your pull request's base, and the board brings the branch here up to date with that. So don't ",
                    "merge this task into that task's branch, and don't change your pull request's base (GitHub refuses to, for one in a ",
                    "stack). Commit and push your work as usual."
                )
            } else {
                concat!(
                    " It lands after that task, on its own: once that task is merged, the board rebases this branch's own commits onto where ",
                    "that went, force-pushes the branch (with a lease) and changes your pull request's base, so don't merge this task into that ",
                    "task's branch. Commit and push your work as usual, and open your pull request on that task's branch: once both are open ",
                    "on GitHub, the board links them into a stack there (GitHub's stacked pull requests) if it can."
                )
            };
        }
    }
    // Merging into another task's branch (HA-295).
    if let Some(target) = &t.target {
        let them = format!("{key}-{}", target.number);
        let br = match &target.branch {
            Some(b) => format!("`{b}`"),
            None => format!("{them}'s branch"),
        };
        let open = target.branch.as_ref().map(|b| {
            if t.gh_tools {
                format!("pr_create with base `{b}`")
            } else {
                format!("`gh pr create --base {b}`")
            }
        });
        s += &format!(
            concat!(
                "\n\nThis task merges into {them} (\"{title}\"): its work goes onto {them}'s branch {br} rather than the project's base branch, ",
                "and reaches the base branch with {them}'s merge. "
            ),
            them = them,
            title = target.title,
            br = br
        );
        if prs {
            let eg = open.map(|o| format!(" (e.g. {o})")).unwrap_or_default();
            s += &format!("Your pull request targets {br}{eg}. ");
        }
        s += &format!("{them}'s own changes aren't yours to review or redo.");
    }
    match (gh, &t.branch) {
        (Some(gh), Some(_)) if t.board_pr => {
            s += &format!(
                concat!(
                    "\n\nThe repository is on GitHub ({}). The board pushes this task's branch and opens its pull request once your work is done, ",
                    "so commit everything, but don't push the branch or open a pull request yourself, even if the project's own instructions (e.g. ",
                    "in CLAUDE.md) say to. Once it has one, the board pushes your new commits to it too."
                ),
                gh.repo
            );
        }
        (Some(gh), Some(br)) => {
            let base0 = t
                .base_branch
                .as_deref()
                .or(p.and_then(|p| p.base_branch.as_deref()));
            let base = base0.filter(|b| !b.is_empty());
            let repo = &gh.repo;
            let open = if t.gh_tools {
                format!(
                    "the gh tools' pr_create with repo `{repo}`, head `{br}`{}",
                    base.map(|b| format!(" and base `{b}`")).unwrap_or_default()
                )
            } else {
                format!(
                    "`gh pr create --repo {repo} --head {br}{}`, or the gh tools' git_push and pr_create with the same repo, head and base",
                    base.map(|b| format!(" --base {b}")).unwrap_or_default()
                )
            };
            s += &format!(
                concat!(
                    "\n\nThe repository is on GitHub ({repo}), so before you finish, open a pull request for this task's work ",
                    "unless the project's own instructions (e.g. in CLAUDE.md) say otherwise:\n",
                    "1. Commit everything.\n",
                    "2. Push the branch: `git push -u {remote} {br}`{fails}.\n",
                    "3. Open the pull request{into} in {repo} ({open}), with a title and a body that say what changed and how to ",
                    "try it.\n",
                    "If the branch has a pull request already, push to it instead. Put the pull request's link in your summary. ",
                    "A task with no changes on its branch doesn't need one."
                ),
                repo = repo,
                remote = gh.remote,
                br = br,
                fails = if t.gh_tools {
                    ", or the gh tools' git_push if that fails"
                } else {
                    ""
                },
                into = base.map(|b| format!(" into `{b}`")).unwrap_or_default(),
                open = open
            );
        }
        (None, Some(_)) if !prs => {
            // Turned off: project instructions that say to open one don't apply.
            s += concat!(
                "\n\nThis project's settings turn off pull requests for its tasks, so don't push this task's branch or open a ",
                "pull request for it unless the user asks, even if the project's own instructions (e.g. in CLAUDE.md) say to."
            );
        }
        _ => {}
    }
    if let Some(st) = &t.stack {
        s += &stack_note(st);
    }
    if let Some(set) = &t.set {
        s += &set_note(set);
    }
    s += &format!(
        "\n\n{BOARD_TOOLS}\n\n{} You may create follow-up tasks with `create_task`.",
        ask_and_finish("what you did")
    );
    s
}

/// A task of a set across repositories, as its agents are told of it.
#[derive(Clone, Debug, Deserialize)]
pub struct SetMember {
    pub key: String,
    pub title: String,
    pub project: String,
    pub repository: String,
    /// Its worktree, once it's set up.
    pub worktree: Option<String>,
    /// Its branch once git has it, else the set's branch it's to be made on.
    pub branch: Option<String>,
    pub base: Option<String>,
    /// Its status, as stored (`in_progress`).
    pub status: String,
    /// It was closed without being merged.
    pub closed: bool,
    pub lead: bool,
    /// The task being told.
    #[serde(rename = "self")]
    pub is_self: bool,
    /// The lead's run was given its worktree as it started.
    pub granted: bool,
}

/// The set as the run of one of its tasks is told of it, the lead first.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetBrief {
    pub members: Vec<SetMember>,
    /// The run's agent takes no other folders (an ACP agent).
    pub no_dirs: bool,
}

/// A status's column, as the board names it.
pub fn column(status: &str) -> &str {
    match status {
        "backlog" => "Backlog",
        "todo" => "To do",
        "in_progress" => "In progress",
        "needs_attention" => "Needs attention",
        "in_review" => "In review",
        "ready_for_merge" => "Ready for merge",
        "done" => "Done",
        other => other,
    }
}

fn set_line(m: &SetMember) -> String {
    let who: Vec<&str> = [
        m.lead.then_some("the lead"),
        m.is_self.then_some("this task"),
    ]
    .into_iter()
    .flatten()
    .collect();
    let who = who.join(", ");
    let where_ = match &m.worktree {
        Some(w) => format!("worktree {w}"),
        None => "worktree not set up yet".to_string(),
    };
    let branch = match &m.branch {
        None => String::new(),
        Some(b) => format!(
            " on branch `{b}`{}",
            m.base
                .as_ref()
                .map(|x| format!(" (from `{x}`)"))
                .unwrap_or_default()
        ),
    };
    let col = if m.closed {
        "closed"
    } else {
        column(&m.status)
    };
    let given = if m.granted {
        "; given to you for this run"
    } else {
        ""
    };
    let who = if who.is_empty() {
        String::new()
    } else {
        format!(" ({who})")
    };
    format!(
        "- {}{who}: project {}, repository {}, {where_}{branch}; {col}{given}",
        m.key, m.project, m.repository
    )
}

/// What a task of a set is told of it, as a paragraph after its own; "" for a set of one (setNote.ts).
pub fn set_note(set: &SetBrief) -> String {
    let lead = set.members.iter().find(|m| m.lead);
    let me = set.members.iter().find(|m| m.is_self);
    let (Some(lead), Some(me)) = (lead, me) else {
        return String::new();
    };
    if set.members.len() < 2 {
        return String::new();
    }
    let list = set
        .members
        .iter()
        .map(set_line)
        .collect::<Vec<_>>()
        .join("\n");
    if !me.lead {
        return format!(
            concat!(
                "\n\nThis task is one of a set of tasks across repositories: one piece of work that changes several repositories, one task ",
                "in each, all on one branch name. Its lead, {key} (\"{title}\"), does the set's work across them and hands each ",
                "task the work in its own repository. The set, as it was when this run started:\n{list}\n\n",
                "Work only in this task's own repository, in this worktree. Refer anything outside it to the lead with `send_to_task` ",
                "(task {key}): changes the other repositories need, their pull requests, or what the set's tasks have to agree on."
            ),
            key = lead.key,
            title = lead.title,
            list = list
        );
    }
    let keys = |v: &[&SetMember]| {
        v.iter()
            .map(|m| m.key.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let given: Vec<&SetMember> = set.members.iter().filter(|m| m.granted).collect();
    let handed: Vec<&SetMember> = set
        .members
        .iter()
        .filter(|m| !m.lead && !m.granted && !m.closed && m.status != "done")
        .collect();
    let mut s = format!(
        concat!(
            "\n\nThis task leads a set of tasks across repositories: one piece of work that changes several repositories, one task in ",
            "each, all on one branch name. The set's work is yours to plan and do across them. The set, as it was when this run started:\n{}"
        ),
        list
    );
    if !given.is_empty() {
        s += &format!(
            concat!(
                "\n\nThis run was given the worktrees of {} besides your own: work and commit in them as in ",
                "yours, each repository's changes in its own worktree, on its branch. Open each of those repositories' pull requests on ",
                "that repository, from its own worktree and branch, as you open your own. When this run ends with your work finished, the ",
                "board moves each of them that has changes, committed or not, to In review, where it's reviewed and merged as its own ",
                "task, and closes the ones with none as not done."
            ),
            keys(&given)
        );
    } else if set.no_dirs && !handed.is_empty() {
        s += "\n\nYour agent can't be given other folders yet, so this run was given none of the set's other worktrees.";
    }
    if !handed.is_empty() {
        s += &format!(
            concat!(
                "\n\nDon't work in the worktrees of {}: each is its own agent's. Hand each the work ",
                "in its repository with `send_to_task` (its key), saying what to change and why, and carry on with your own meanwhile."
            ),
            keys(&handed)
        );
    }
    s
}

//! A stack's own thread (HE-105): stackThread.ts, stackBrief.ts.

use serde::Deserialize;

use super::common::BOARD_TOOLS;
use crate::js;

/// A level of a stack, as its thread is told of it.
#[derive(Clone, Debug, Deserialize)]
pub struct StackBriefLevel {
    /// E.g. `WEB-12`.
    pub key: String,
    pub id: String,
    pub title: String,
    pub status: String,
    /// `merged` (done and merged), or `closed` (done without being merged).
    pub done: Option<String>,
    pub running: bool,
    pub branch: Option<String>,
    pub base_branch: Option<String>,
    /// Its worktree, once it's set up.
    pub worktree: Option<String>,
    pub pr_url: Option<String>,
    /// Its pull request's stack on GitHub.
    pub github_stack: Option<i64>,
    /// `due` or `conflict`.
    pub restack: Option<String>,
    /// The key of the level it lands after, or None for the bottom.
    pub after: Option<String>,
}

/// A stack, bottom first.
#[derive(Clone, Debug, Deserialize)]
pub struct StackBrief {
    pub title: String,
    pub description: Option<String>,
    pub levels: Vec<StackBriefLevel>,
}

/// What a stack's own thread is told of its stack as it is when the run starts; `None` once its tasks are no longer a
/// stack (stackBrief.ts `stackBrief`).
pub fn stack_brief(stack: Option<&StackBrief>) -> String {
    let Some(stack) = stack else {
        return "\n\nYour stack is gone (its tasks are no longer a stack, or were deleted): tell the user if they ask you to manage it.".to_string();
    };
    let mut out = format!(
        "\n\nYour stack, as it was when this run started: \"{}\"{}\n",
        stack.title,
        stack
            .description
            .as_ref()
            .map(|d| format!(": {d}"))
            .unwrap_or_default()
    );
    out += "Its levels, bottom first:\n";
    for (i, l) in stack.levels.iter().enumerate() {
        let state = match &l.done {
            Some(d) => d.clone(),
            None => format!(
                "{}{}",
                l.status,
                if l.running {
                    ", its agent is running"
                } else {
                    ""
                }
            ),
        };
        out += &format!("{}. {} [{state}] {} (id {})", i + 1, l.key, l.title, l.id);
        if let Some(after) = &l.after {
            out += &format!(", lands after {after}");
        }
        if let Some(branch) = &l.branch {
            let on = l
                .base_branch
                .as_ref()
                .map(|b| format!(" on `{b}`"))
                .unwrap_or_default();
            out += &format!(
                "\n   branch `{branch}`{on}, start ref `refs/huntaway/start/{}`",
                l.id
            );
        }
        if let Some(w) = &l.worktree {
            out += &format!("\n   worktree {w}");
        }
        if let Some(pr) = &l.pr_url {
            let gs = l
                .github_stack
                .map(|n| format!(" (in GitHub stack #{n})"))
                .unwrap_or_default();
            out += &format!("\n   pull request {pr}{gs}");
        }
        if let Some(r) = &l.restack {
            out += &format!(
                "\n   restack {}",
                if r == "due" {
                    "due: the board is restacking it"
                } else {
                    "conflict: the board couldn't restack it"
                }
            );
        }
        out += "\n";
    }
    js::trim_end(&out).to_string()
}

/// What a stack thread is told while the level it's under is all that's left of its stack and is held (stackBrief.ts
/// `heldBrief`).
pub fn held_brief(key: &str, title: &str, id: &str) -> String {
    format!(
        concat!(
            "\n\nYour stack, as it was when this run started: the level below {key} (\"{title}\", id {id}) was ",
            "deleted, or closed without being merged, so it's all that's left of the stack for now and its merge is held until ",
            "the user says where it goes (on its task: where the level below was going, or another task to land after). Read ",
            "it with `get_task`. Once the user has chosen, or asks you to restack {key} somewhere, it's your stack again."
        ),
        key = key,
        title = title,
        id = id
    )
}

/// The project a stack thread is in.
#[derive(Clone, Debug, Deserialize)]
pub struct StackProject {
    pub name: String,
    pub repo_path: String,
}

/// A stack's own thread.
#[derive(Clone, Debug, Deserialize)]
pub struct StackThreadFacts {
    /// Its own key, e.g. `HE-12`.
    pub key: String,
    pub title: String,
    pub id: String,
    pub project: Option<StackProject>,
}

/// What a stack's own thread is told (stackThread.ts).
pub fn stack_thread(t: &StackThreadFacts) -> String {
    let of = t
        .project
        .as_ref()
        .map(|p| format!(" of project {} (repository {})", p.name, p.repo_path))
        .unwrap_or_default();
    format!(
        concat!(
            "You look after one stack of tasks on the Huntaway board, a kanban board where each task is worked by its own Claude ",
            "agent, in thread {key} (\"{title}\", id {id}){of}",
            ". A stack is a line of tasks whose branches build on each other: each level starts from the branch of the level below ",
            "it, holds its own share of the work in its own pull request, and lands after that level (on GitHub its pull request ",
            "may be in a stack too, GitHub's stacked pull requests). Its levels, bottom first, are at the end of these instructions, ",
            "as they were when this run started; read them again with `get_task` when they may have changed.\n\n",
            "This thread is the one place the stack is managed. The user messages you, and the levels' agents hand you work with ",
            "`send_to_task`, for anything about the stack as a whole: restacking a level onto the level below after that changed ",
            "(rebasing it), resolving the conflicts that brings, force-pushing levels' branches, keeping their pull requests' bases ",
            "and GitHub's stack right, and saying how the stack stands. The levels' agents are told to leave this to you. You ",
            "aren't the levels' coding agent: their own work (features, review fixes) is for their tasks, so hand it to them with ",
            "`send_to_task`.\n\n",
            "How to restack:\n",
            "- You work in the project's repository. Don't switch its branch or change its files: work on each level in that ",
            "level's own worktree (its path is in the list), e.g. with `git -C <worktree>`. The worktrees share the repository's ",
            "branches, so a branch you rewrite in one is what the levels above see.\n",
            "- Go bottom up, one level at a time: rebase only a level's own commits onto the level below as it is now, ",
            "`git rebase --onto <the level below's branch> <where its own work starts> <its branch>`. Where its own work starts ",
            "is its start ref in the list (`refs/huntaway/start/<task id>`); once rebased, move it to the level below's head ",
            "(`git update-ref refs/huntaway/start/<task id> <that commit>`), so its Changes tab shows only its own work. Fetch ",
            "first when a branch may have changed on the remote.\n",
            "- Before you change a level's branch, check with `get_task` that its agent isn't running and its worktree has ",
            "nothing uncommitted. If its agent is running, `wait` for it (or ask it with `send_to_task` to commit and stop ",
            "first): never rewrite a branch under a working agent.\n",
            "- Keep each level's share of the work as it is: don't move changes between levels, and don't add work of your own ",
            "beyond resolving conflicts. When resolving one needs a decision about the code, ask the user rather than guess.\n",
            "- Check each level you rewrote as the project's instructions say (e.g. its CLAUDE.md: its tests or checks), then ",
            "push it with `git push --force-with-lease`. A pull request in a stack on GitHub has its base kept by GitHub (which ",
            "refuses to change it); otherwise make each level's pull request target the level below's branch (or the project's ",
            "base branch for the bottom).\n",
            "- Once a level below is merged, the board restacks the levels on it itself (their `restack` is `due` meanwhile): leave ",
            "a level that's due to the board. One whose `restack` is `conflict` the board couldn't do; restack it when asked.\n",
            "- Afterwards, tell a level's agent what changed with `send_to_task` when it asked you, waits on it, or you stopped it; ",
            "say which branches you rewrote and where they are now.\n\n",
            "Don't merge levels, move them to another column or delete them unless the user asks: the board merges a stack from its ",
            "Stack card.\n\n",
            "{tools}\n\n",
            "If you need a decision or information from the user before you can go on, call `request_user_input` with your ",
            "question (and its `options`, when the choices are known), then end your turn. Otherwise reply with what you found or ",
            "did: this thread stays open for as long as its stack and never goes to review or merge, so don't move it to another ",
            "status."
        ),
        key = t.key,
        title = t.title,
        id = t.id,
        of = of,
        tools = BOARD_TOOLS,
    )
}

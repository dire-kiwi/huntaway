//! A workflow's steps and columns: workflowStep.ts, workflowDone.ts, workflowFixes.ts.

use serde::Deserialize;

use super::review::{UserReplies, user_said};
use crate::js;

/// How much of the task agent's last message, and of an earlier step's output, goes in a prompt.
const QUOTE_CHARS: usize = 6000;

/// Each line quoted, cut to `QUOTE_CHARS` (the workflows' own quoting, which trims first).
pub fn workflow_quote(s: &str) -> String {
    let mut t = js::trim(s).to_string();
    if t.chars().count() > QUOTE_CHARS {
        t = format!("{} [...]", t.chars().take(QUOTE_CHARS).collect::<String>());
    }
    t.split('\n')
        .map(|l| format!("> {}", l.strip_suffix('\r').unwrap_or(l)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What an agent step's prompt needs to know about the task's work.
#[derive(Clone, Debug, Deserialize)]
pub struct WorkflowWork {
    pub key: String,
    pub branch: String,
    pub base: Option<String>,
    pub commit: String,
    /// The branch has no commits of its own.
    pub elsewhere: bool,
    /// Its work starts later than where it left its base branch.
    pub own_start: bool,
    pub last_message: Option<String>,
}

/// What a step reports: a verdict (`submit_review`) or text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepOutput {
    Verdict,
    Text,
}

/// A workflow's agent step.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowStepFacts {
    pub title: String,
    pub description: String,
    #[serde(rename = "pr_url")]
    pub pr_url: Option<String>,
    pub work: WorkflowWork,
    pub workflow: String,
    pub step: String,
    /// What the step is asked to do, its templates filled in.
    pub instructions: String,
    pub output: StepOutput,
    pub skills: Vec<String>,
    pub codex: bool,
    /// What the steps before it said: (name, output).
    pub earlier: Vec<(String, String)>,
    pub replies: Option<UserReplies>,
    /// The serious issues it found the last time it ran, which the agent was asked to fix.
    pub recheck: Vec<String>,
    /// It works on what the steps before it said, not on the task's work.
    pub input_only: bool,
    /// It goes on from its conversation the last time it ran.
    pub continued: bool,
}

/// What a workflow's agent step is asked (workflowStep.ts).
pub fn workflow_step(t: &WorkflowStepFacts) -> String {
    let work = &t.work;
    let mut p = format!(
        "You are \"{}\", a step of the workflow \"{}\", for task {}: \"{}\".\n",
        t.step, t.workflow, work.key, t.title
    );
    if t.continued {
        if t.input_only {
            p += "\nThis goes on from your conversation the last time this step ran. Work on what the steps before you say now, below, rather than on what they said then.\n";
        } else {
            p += &format!(
                "\nThis goes on from your conversation the last time this step ran. The work may have changed since: read it as it is now (commit {}), rather than going by what you saw then.\n",
                work.commit
            );
        }
    }
    let description = js::trim(&t.description);
    if t.input_only {
        p += concat!(
            "\nYou work on what the steps before you said, which is below, rather than on the task's changes: you don't need to read ",
            "them unless your instructions ask you to.\n"
        );
        if t.earlier.is_empty() {
            p += "\nNo step before you wrote any output.\n";
        }
    } else if !description.is_empty() {
        p += &format!("\nThe task's description:\n\n{description}\n");
    }
    let (branch, commit) = (&work.branch, &work.commit);
    if t.input_only {
        // Not where the work is.
    } else if work.elsewhere {
        p += &format!(
            concat!(
                "\nThe task's branch `{branch}`, checked out in your working directory, has no commits of its own (it's still at commit ",
                "{commit}), so the agent made its changes somewhere else, such as in another repository, or made none. Find them from what ",
                "it says it did"
            ),
            branch = branch,
            commit = commit
        );
        if let Some(url) = t.pr_url.as_deref().filter(|u| !u.is_empty()) {
            p += &format!(" and from the task's pull request, {url}");
        }
        p += " (the gh MCP server's `pr_view` and `pr_diff` tools take a pull request's URL).\n";
        match js::trimmed(work.last_message.as_deref()) {
            Some(m) => p += &format!("\nThe agent's last message:\n\n{}\n", workflow_quote(m)),
            None => p += "\nThe agent didn't leave a message saying what it did.\n",
        }
    } else if let (true, Some(b)) = (work.own_start, &work.base) {
        p += &format!(
            concat!(
                "\nThe work is on branch `{branch}` (commit {commit}), checked out in your working directory. It started from commit {b}, ",
                "after where it left its base branch, so its pull request's diff (if it has one) also has commits that aren't its own: read ",
                "the branch's changes (`git diff {b}...HEAD`, `git log {b}..HEAD`) rather than `pr_diff`.\n"
            ),
            branch = branch,
            commit = commit,
            b = b
        );
    } else {
        let fallback = match &work.base {
            Some(base) => {
                format!("the branch's changes (`git diff {base}...HEAD`, `git log {base}..HEAD`)")
            }
            None => "the branch's commits".to_string(),
        };
        p += &format!(
            concat!(
                "\nThe work is on branch `{branch}` (commit {commit}), checked out in your working directory. Find its pull request with the ",
                "gh MCP server's `pr_view` tool (pr `{branch}`) and read its changes (`pr_diff`). If it has no pull request, read {fallback} ",
                "instead.\n"
            ),
            branch = branch,
            commit = commit,
            fallback = fallback
        );
    }
    if let Some(r) = &t.replies
        && !t.input_only
    {
        p += &user_said(&r.replies, r.earlier > 0);
    }
    for (name, said) in &t.earlier {
        p += &format!(
            "\nThe step \"{name}\" before you said:\n\n{}\n",
            workflow_quote(said)
        );
    }
    let ins = js::trim(&t.instructions);
    if !ins.is_empty() {
        p += &format!("\n{ins}\n");
    }
    if !t.skills.is_empty() {
        let named: Vec<String> = t
            .skills
            .iter()
            .map(|s| format!("`{}{s}`", if t.codex { "$" } else { "/" }))
            .collect();
        p += &format!(
            concat!(
                "\nUse {} while you work: {}",
                "{}. If a skill asks for something against the rest of this message (changing files, say), ",
                "follow this message instead.\n"
            ),
            if t.skills.len() == 1 {
                "this skill"
            } else {
                "these skills"
            },
            named.join(", "),
            if t.codex {
                ""
            } else {
                " (invoke each with the `Skill` tool)"
            }
        );
    }
    match t.output {
        StepOutput::Verdict => {
            p += concat!(
                "\nDon't change anything. When you're done, call `submit_review` once. If anything must be fixed before merging (for ",
                "example, a bug you confirmed), the verdict is `needs_fixes` and each such problem goes in `serious_issues`, with where it ",
                "is, what goes wrong and how to fix it. Otherwise the verdict is `pass`. Put minor issues and suggestions in the summary, ",
                "and list each of them in `minor_issues` too. Then end your turn with a short summary."
            );
            if !t.recheck.is_empty() {
                p += "\n\nThe last time this step ran it found these serious issues, and the agent was asked to fix them. Check that they're fixed:\n";
                for i in &t.recheck {
                    p += &format!("\n- {i}");
                }
            }
        }
        StepOutput::Text => {
            p += "\nDon't change anything. Your last message is this step's output, shown as it is on the task: end your turn with only that, without a preamble.";
        }
    }
    p
}

fn listed<S: AsRef<str>>(then: &[S]) -> String {
    match then.len() {
        0 => String::new(),
        1 => then[0].as_ref().to_string(),
        n => {
            let head: Vec<&str> = then[..n - 1].iter().map(AsRef::as_ref).collect();
            format!("{} and {}", head.join(", "), then[n - 1].as_ref())
        }
    }
}

/// After a column's prompt: how the agent says its work there is done, and what the board does then; "" when there's
/// nothing to say. `finish`: the column waits for `finish_work`.
pub fn workflow_done<S: AsRef<str>>(then: &[S], finish: bool) -> String {
    if then.is_empty() && !finish {
        return String::new();
    }
    let mut p = if finish {
        concat!(
            "When the work you were asked for here is complete, call `finish_work`, then end your turn with a summary of what you did. A turn that ends ",
            "without it leaves the task in Needs attention."
        )
        .to_string()
    } else {
        "When you're done, end your turn with a summary of what you did.".to_string()
    };
    if !then.is_empty() {
        p += &format!(" The board then {}.", listed(then));
    }
    p
}

/// How the merging agent says it's merged when the project's workflow moves the task to Done (in place of
/// `MERGE_DONE`).
pub fn workflow_merge_finish<S: AsRef<str>>(then: &[S]) -> String {
    format!(
        concat!(
            "Once it is merged, call `finish_work`, then end your turn with a summary of what you did: the board then {}. ",
            "Don't set the task's status yourself. A turn that ends without `finish_work` leaves the task in Needs attention."
        ),
        listed(then)
    )
}

/// A numbered list, a blank line between items.
pub fn numbered<S: AsRef<str>>(list: &[S]) -> String {
    list.iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {}", i + 1, s.as_ref()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What the task's agent is sent by a workflow's send step with no message of its own (workflowFixes.ts).
pub fn workflow_fixes<S: AsRef<str>>(workflow: &str, list: &[S]) -> String {
    let what = if list.len() == 1 {
        "a serious issue"
    } else {
        "serious issues"
    };
    format!(
        concat!(
            "The workflow \"{}\" found {} in your changes:\n\n{}\n\nFix them, then commit (and push, if the branch has a pull ",
            "request), and end with a summary of what you changed. You don't have to agree: if you think an issue is mistaken, or fixing it ",
            "needs a decision or information from the user, leave that issue alone and call `request_user_input` explaining your reasoning ",
            "or question, so the task moves to \"Needs attention\" for the user to decide."
        ),
        workflow,
        what,
        numbered(list)
    )
}

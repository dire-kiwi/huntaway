//! What reviewers and summarizers are asked, and what a review found for the agent to fix: quote.ts, review.ts,
//! summary.ts, reviewFixes.ts.

use serde::Deserialize;

use crate::js;

/// Rust's `str::lines`, as quote.ts copies it: split on \n (dropping a \r before it), with no last empty line.
fn lines(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<&str> = s
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if s.ends_with('\n') {
        out.pop();
    }
    out
}

/// Each line of `s` quoted, Markdown style.
pub fn quote(s: &str) -> String {
    lines(s)
        .iter()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `s` cut to `n` characters with " [...]" after it, if it's longer.
pub fn cut_chars(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{} [...]", s.chars().take(n).collect::<String>())
    } else {
        s.to_string()
    }
}

/// `s`'s first `n` characters, or its last with `end`, marked where it was cut.
pub fn clip(s: &str, n: usize, end: bool) -> String {
    let count = s.chars().count();
    if count <= n {
        return s.to_string();
    }
    if end {
        format!("[...] {}", s.chars().skip(count - n).collect::<String>())
    } else {
        format!("{} [...]", s.chars().take(n).collect::<String>())
    }
}

/// How much of the agent's last message goes in a review's or a summary's prompt.
pub const LAST_MESSAGE_CHARS: usize = 6000;
/// How much of each message the user sent goes in.
pub const REPLY_CHARS: usize = 2000;
/// How much of what the agent said before each.
pub const REPLY_CONTEXT_CHARS: usize = 1500;
/// How much of all of them (the latest), in UTF-8 bytes.
pub const REPLIES_CHARS: usize = 12000;
/// How many of the user's latest messages are read for the prompt, at most.
pub const REPLIES: usize = 100;

/// Where the work is: on the branch (`own_start` when it starts after where it left its base branch), or elsewhere.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ReviewWork {
    Branch { own_start: bool },
    Elsewhere { last_message: Option<String> },
}

/// What the user told the task's agent: (what the agent said before, the user's message), oldest first, and how many
/// earlier ones were left out.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct UserReplies {
    pub replies: Vec<(Option<String>, String)>,
    pub earlier: i64,
}

/// The prompt's part on what the user told the task's agent, so reviewers don't raise again what they've decided.
pub fn user_said(replies: &[(Option<String>, String)], earlier: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut len = 0;
    let mut cut = earlier;
    for (said, text) in replies.iter().rev() {
        let mut part = String::new();
        if let Some(s) = js::trimmed(said.as_deref()) {
            part += &format!(
                "The agent:\n\n{}\n\n",
                quote(&clip(s, REPLY_CONTEXT_CHARS, true))
            );
        }
        part += &format!("The user:\n\n{}\n", quote(&clip(text, REPLY_CHARS, false)));
        len += part.len();
        if len > REPLIES_CHARS && !parts.is_empty() {
            cut = true;
            break;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return String::new();
    }
    if cut {
        parts.push("[Earlier messages left out.]\n".to_string());
    }
    parts.reverse();
    format!(
        concat!(
            "\nWhat the user told the task's agent in its thread, after what the agent said before each message. The ",
            "decisions they made there stand, such as limitations they accepted and options they turned down: don't raise ",
            "those again as serious issues, unless you find something about them the user didn't know.\n\n{}"
        ),
        parts.join("\n")
    )
}

/// What a reviewer is asked about.
#[derive(Clone, Debug, Deserialize)]
pub struct ReviewFacts {
    /// The task's key, e.g. `WEB-12`.
    pub key: String,
    pub title: String,
    pub description: String,
    pub pr_url: Option<String>,
    pub branch: String,
    pub base: Option<String>,
    /// The commit reviewed, shortened.
    pub commit: String,
    pub work: ReviewWork,
    /// The serious issues the previous review found, which the agent was asked to fix.
    pub fixed: Vec<String>,
    pub replies: UserReplies,
    /// What to look for: the reviewer's, the project's, or `DEFAULT_REVIEW`, with `review_skills` after it.
    pub instructions: String,
}

fn last_message_part(m: Option<&str>) -> String {
    match js::trimmed(m) {
        Some(m) => format!(
            "\nThe agent's last message:\n\n{}\n",
            quote(&cut_chars(m, LAST_MESSAGE_CHARS))
        ),
        None => "\nThe agent didn't leave a message saying what it did.\n".to_string(),
    }
}

/// What a reviewer is asked (review.ts `review`).
pub fn review(t: &ReviewFacts) -> String {
    let (branch, commit) = (&t.branch, &t.commit);
    let mut p = format!("Review the work on task {}: \"{}\".\n", t.key, t.title);
    let description = js::trim(&t.description);
    if !description.is_empty() {
        p += &format!("\nThe task's description:\n\n{description}\n");
    }
    match (&t.work, &t.base) {
        (ReviewWork::Branch { own_start: true }, Some(b)) => {
            p += &format!(
                concat!(
                    "\nThe work is on branch `{branch}` (commit {commit}), checked out in your working directory. It started from ",
                    "commit {b}, after where it left its base branch, so its pull request's diff (if it has one) also has commits ",
                    "that aren't its own: review the branch's changes (`git diff {b}...HEAD`) rather than `pr_diff`. Read its pull ",
                    "request with the gh MCP server's `pr_view` tool (pr `{branch}`) only for its description and comments.\n"
                ),
                branch = branch,
                commit = commit,
                b = b
            );
        }
        (ReviewWork::Branch { .. }, base) => {
            let fallback = match base {
                Some(base) => format!("the branch's changes (`git diff {base}...HEAD`)"),
                None => "the branch's commits".to_string(),
            };
            p += &format!(
                concat!(
                    "\nThe work is on branch `{branch}` (commit {commit}), checked out in your working directory. Find its pull ",
                    "request with the gh MCP server's `pr_view` tool (pr `{branch}`) and review the pull request's changes ",
                    "(`pr_diff`). If it has no pull request, review {fallback} instead.\n"
                ),
                branch = branch,
                commit = commit,
                fallback = fallback
            );
        }
        (ReviewWork::Elsewhere { last_message }, _) => {
            p += &format!(
                concat!(
                    "\nThe task's branch `{branch}`, checked out in your working directory, has no commits of its own (it's still at ",
                    "commit {commit}, where it started), so the agent made its changes somewhere else, such as in another ",
                    "repository, or made none. Find its changes from what it says it did"
                ),
                branch = branch,
                commit = commit
            );
            if let Some(url) = t.pr_url.as_deref().filter(|u| !u.is_empty()) {
                p += &format!(" and from the task's pull request, {url}");
            }
            p += concat!(
                ", and review them: for a pull request in another repository, the gh MCP server's `pr_view` ",
                "and `pr_diff` tools with its URL; for commits in another checkout, read its files and git history ",
                "there. If the agent didn't change anything that needs reviewing, the verdict is `pass` and the summary says so.\n"
            );
            p += &last_message_part(last_message.as_deref());
        }
    }
    p += &user_said(&t.replies.replies, t.replies.earlier > 0);
    p += &format!(
        concat!(
            "\n{}\n\n",
            "When you're done, call `submit_review` once. If anything must be fixed before merging (for example, a bug you confirmed), the ",
            "verdict is `needs_fixes` and each such problem goes in `serious_issues`, with where it is, what goes wrong and how ",
            "to fix it: they are sent to the task's agent to fix. Otherwise the verdict is `pass`. Put minor issues and ",
            "suggestions in the summary, and list each of them in `minor_issues` too."
        ),
        t.instructions
    );
    if !t.fixed.is_empty() {
        p += "\n\nThe previous review found these serious issues, and the agent was asked to fix them. Check that they're fixed:\n";
        for i in &t.fixed {
            p += &format!("\n- {i}");
        }
    }
    p
}

fn skills_named<S: AsRef<str>>(skills: &[S], codex: bool) -> String {
    skills
        .iter()
        .map(|s| format!("`{}{}`", if codex { "$" } else { "/" }, s.as_ref()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The skills a reviewer uses, after its instructions (`/name`, or `$name` on Codex).
pub fn review_skills<S: AsRef<str>>(skills: &[S], codex: bool) -> String {
    if skills.is_empty() {
        return String::new();
    }
    format!(
        "\n\nUse {} while you review: {}{}.",
        if skills.len() == 1 {
            "this skill"
        } else {
            "these skills"
        },
        skills_named(skills, codex),
        if codex {
            ""
        } else {
            " (invoke each with the `Skill` tool)"
        }
    )
}

/// How the board asks for a summary to be written, unless the summarizer has a prompt of its own.
pub const SUMMARY_WRITING: &str = concat!(
    "\nThe user reads your summary before they merge the work, to see what it does without reading the whole diff. Write ",
    "it in Markdown, briefly: start with a sentence or two on what changed and why, then the main changes (grouped by ",
    "area, naming the files or modules where it helps), any decisions or behaviour changes worth knowing about, and ",
    "how to try it if that isn't obvious. Leave out what the diff makes plain at a glance, and don't review the work or ",
    "pad it out.\n"
);

/// What a summarizer is asked about.
#[derive(Clone, Debug, Deserialize)]
pub struct SummaryFacts {
    /// The task's key, e.g. `WEB-12`.
    pub key: String,
    pub title: String,
    pub description: String,
    pub pr_url: Option<String>,
    /// What its passed review said, if it has one.
    pub review: Option<String>,
    pub branch: String,
    pub base: Option<String>,
    pub commit: String,
    /// The branch has no commits of its own: the agent's `last_message` says where the work is.
    pub elsewhere: bool,
    /// Its work starts after where it left its base branch, at `base`.
    pub own_start: bool,
    pub last_message: Option<String>,
    /// The summarizer's own prompt and skills.
    pub prompt: Option<String>,
    pub skills: Vec<String>,
    pub codex: bool,
}

/// What a summarizer is asked (summary.ts).
pub fn summary(t: &SummaryFacts) -> String {
    let (branch, commit) = (&t.branch, &t.commit);
    let mut p = format!(
        "Summarise the changes made for task {}: \"{}\".\n",
        t.key, t.title
    );
    let description = js::trim(&t.description);
    if !description.is_empty() {
        p += &format!("\nThe task's description:\n\n{description}\n");
    }
    match &t.base {
        Some(b) if !t.elsewhere && t.own_start => {
            p += &format!(
                concat!(
                    "\nThe work is on branch `{branch}` (commit {commit}), checked out in your working directory. It started from ",
                    "commit {b}, after where it left its base branch, so its pull request's diff (if it has one) also has commits ",
                    "that aren't its own: read the branch's changes (`git diff {b}...HEAD`, and `git log {b}..HEAD`) rather than ",
                    "`pr_diff`. Read its pull request with the gh MCP server's `pr_view` tool (pr `{branch}`) only for its description.\n"
                ),
                branch = branch,
                commit = commit,
                b = b
            );
        }
        base if !t.elsewhere => {
            let fallback = match base {
                Some(base) => format!(
                    "the branch's changes (`git diff {base}...HEAD`, and `git log {base}..HEAD`)"
                ),
                None => "the branch's commits".to_string(),
            };
            p += &format!(
                concat!(
                    "\nThe work is on branch `{branch}` (commit {commit}), checked out in your working directory. Find its pull ",
                    "request with the gh MCP server's `pr_view` tool (pr `{branch}`) and read its changes (`pr_diff`). If it has no ",
                    "pull request, read {fallback} instead.\n"
                ),
                branch = branch,
                commit = commit,
                fallback = fallback
            );
        }
        _ => {
            p += &format!(
                concat!(
                    "\nThe task's branch `{branch}`, checked out in your working directory, has no commits of its own (it's still at ",
                    "commit {commit}), so the agent made its changes somewhere else, such as in another repository. Find them from ",
                    "what it says it did"
                ),
                branch = branch,
                commit = commit
            );
            if let Some(url) = t.pr_url.as_deref().filter(|u| !u.is_empty()) {
                p += &format!(" and from the task's pull request, {url}");
            }
            p += ".\n";
            p += &last_message_part(t.last_message.as_deref());
        }
    }
    if let Some(r) = js::trimmed(t.review.as_deref()) {
        p += &format!("\nIts review passed. The reviewer said:\n\n{}\n", quote(r));
    }
    match js::trimmed(t.prompt.as_deref()) {
        Some(custom) => {
            p += &format!(
                "\nThe user reads your summary before they merge the work. Write it as they ask:\n\n{custom}\n"
            )
        }
        None => p += SUMMARY_WRITING,
    }
    if !t.skills.is_empty() {
        p += &format!(
            concat!(
                "\nUse {} while you write the summary: {}{}. ",
                "If a skill asks for something against the rest of this message (changing files, or ending with more than the summary), follow this message instead.\n"
            ),
            if t.skills.len() == 1 {
                "this skill"
            } else {
                "these skills"
            },
            skills_named(&t.skills, t.codex),
            if t.codex {
                ""
            } else {
                " (invoke each with the `Skill` tool)"
            }
        );
    }
    p += "\nDon't change anything. Your last message is the summary, shown as it is on the task: end your turn with only the summary, without a preamble.";
    p
}

/// How many serious issues a review found, e.g. "The 2 reviewers found 3 serious issues".
pub fn review_found(issues: usize, reviewers: i64) -> String {
    let what = if issues == 1 {
        "serious issue"
    } else {
        "serious issues"
    };
    if reviewers <= 1 {
        format!("The review found {issues} {what}")
    } else {
        format!("The {reviewers} reviewers found {issues} {what}")
    }
}

/// A review's serious issues as a numbered list.
pub fn review_issues<S: AsRef<str>>(issues: &[S]) -> String {
    issues
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {}", i + 1, s.as_ref()))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What a review found, for the task's agent to fix (reviewFixes.ts).
pub fn review_fixes<S: AsRef<str>>(issues: &[S], reviewers: i64) -> String {
    // Each reviewer reports what it found, so two may describe the same problem.
    let overlap = if reviewers > 1 {
        "Each issue says which reviewer found it, and some may be the same problem. "
    } else {
        ""
    };
    format!(
        concat!(
            "{} in your changes:\n\n{}\n\n{}Fix them, then commit (and push, if the branch has a pull request), and end ",
            "with a summary of what you changed. You don't have to agree with the reviewer: if you think an issue is mistaken, or ",
            "fixing it needs a decision or information from the user, leave that issue alone and call `request_user_input` ",
            "explaining your reasoning or question, so the task moves to \"Needs attention\" for the user to decide."
        ),
        review_found(issues.len(), reviewers),
        review_issues(issues),
        overlap
    )
}

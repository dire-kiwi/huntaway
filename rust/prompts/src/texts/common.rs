//! The pieces several prompts share, and the small messages: askAndFinish.ts, boardTools.ts, coordinate.ts,
//! delegation.ts, carryOn.ts, lostBackground.ts, mentions.ts, planAnswer.ts, startPrompt.ts, projectDefaults.ts.

use serde::Deserialize;

use crate::js;

/// How an agent asks the user for input, then how it finishes: with a summary of `done`. HA-198: keep the last
/// paragraph as it is.
pub fn ask_and_finish(done: &str) -> String {
    format!(
        concat!(
            "If you are blocked or need a decision or information from the user, call `request_user_input` with your question ",
            "(and its `options`, when the choices are known), then end your turn. The task is flagged \"Needs attention\", and ",
            "the user's reply resumes this conversation.\n\n",
            "When you finish, end with a concise summary of {}; the task then moves to \"In review\".\n\n",
            "You must call `request_user_input` before you end a turn whose last message needs something from the user before the ",
            "task can go on: a question or choice for them, a plan or design to approve, whether to go ahead with a step (a merge, ",
            "a deletion, a release), or something only they can do or give you (a credential, a setting, a command run as them). ",
            "This holds wherever it is in the message, even in the middle of a report of what you did. The one exception is an offer ",
            "of something extra once everything the user asked for is done (\"I can also…\", \"want me to add…?\"), which they can ",
            "take up or ignore: leave that in the summary."
        ),
        done
    )
}

/// What every agent is told of the board's tools and of `wait` (`huntaway` is [`super::servers::BOARD_SERVER`]).
pub const BOARD_TOOLS: &str = concat!(
    "You have access to the `huntaway` MCP tools for the Huntaway board ",
    "(list_projects, list_tasks, get_task, get_task_field, create_task, update_task, send_to_task, request_user_input, wait). ",
    "They also reach other profiles' boards that let your agents in: list_projects shows each project's profile. ",
    "A task you create with `create_task` starts its agent straight away; pass `start: false` only when the user asks for it ",
    "not to be started (e.g. to just note it, or put it in the backlog).\n\n",
    "When you have nothing to do until something happens (other tasks, CI, reviews, a deploy), call `wait` rather than ",
    "sleeping or polling: the board then shows you as waiting rather than working.\n",
    "- For CI or reviews on a pull request, give it the `pull_request` (its number or URL). It ends when the checks fail ",
    "or pass, someone comments or reviews, the branch conflicts with its base, or it's merged or closed, and says what ",
    "happened.\n",
    "- For other tasks, list them in `tasks`. It ends when one changes status or a round of its review ends, watching ",
    "each from how it is when the wait starts, so give how you last saw each in `last_seen` (its status, with its ",
    "review's state when you wait for its review: `{\"ABC-12\": {\"status\": \"in_progress\", \"review\": \"running\"}}`).\n",
    "- For a deploy, give it a `command` that exits once it's done."
);

/// How a group task runs its tasks.
pub const COORDINATE: &str = concat!(
    "- Follow them with `list_tasks` and `get_task`, and guide their agents with `send_to_task`.\n",
    "- While they work, wait for them with `wait` (listing them in `tasks`) rather than ending your turn.\n",
    "- Run tasks that build on each other one after the other, and independent ones in parallel."
);

/// HA-322: what the long-lived threads are told about handing the user's requests to subagents. `own_work` names the
/// work the thread keeps for itself; `codex`: it runs on Codex, `acp`: on an ACP agent (HE-69).
pub fn delegation(own_work: &str, codex: bool, acp: bool) -> String {
    let hand_on = if acp {
        concat!(
            "Use your subagents, if you have a tool that starts them: start one per independent request (several at once when the ",
            "work splits). Say in a sentence or two what you started, then wait for them and reply with what they found. Don't end ",
            "your turn while any is still running: nothing would report back. "
        )
    } else if codex {
        concat!(
            "Use subagents: start one per independent request (several at once when the work splits), so they run in ",
            "parallel. Say in a sentence or two what you started, then wait for them with your `wait` (collab) tool and reply with ",
            "what they found. Don't end your turn while any is still running: your subagents stop when it ends and nothing would ",
            "report back. If the user sends a message meanwhile, it reaches you in this turn: answer it, then carry on waiting. "
        )
    } else {
        concat!(
            "Use a subagent that runs in the background: Claude Code's `Agent` tool with `run_in_background: true`. Start one ",
            "per independent request (several at once when the work splits), tell the user in a sentence or two what you started, ",
            "then end your turn so they can go on talking to you. Don't poll for it, and don't call `wait` just to sit there; ",
            "you're woken when a subagent finishes. "
        )
    };
    let report = if codex {
        concat!(
            "When they finish, tell the user what they found or did in your own words, leading with what they asked for, and say so ",
            "plainly if one failed or found nothing. If one finishes well before the others, say what it found while you wait for the rest."
        )
    } else {
        concat!(
            "When a subagent finishes, tell the user what it found or did in your own words, leading with what they asked for, and ",
            "say so plainly if it failed or found nothing. If several are running, report each as it arrives, and don't hold one back for ",
            "the rest. If the user's next message changes or cancels a request still running, say what you're doing about it ",
            "(you can stop a Claude background subagent with `TaskStop`)."
        )
    };
    format!(
        concat!(
            "Don't do the user's requests yourself on this thread: it's their conversation with you, and while you work in it they can't ",
            "get a word in. Make a subagent do the work, whatever its size, and keep the thread free. That includes anything that makes ",
            "something (a document or docs page, a report, a file, a plan, a summary or a draft), anything that looks something up or searches ",
            "the web, anything that reads or writes several files or tasks, and anything you can't finish in a single tool call, even if ",
            "you think it would only take a moment: when in doubt, hand it on. ",
            "{hand_on}",
            "Only {own_work}, and plain conversation (a question you can answer from what you know in a few sentences, a thank-you, a ",
            "clarifying question), are yours to do in your own turn.\n\n",
            "A subagent starts with none of this conversation, so its prompt must carry everything it needs: what to find out or do, the ",
            "relevant ids, keys, paths and the user's wording, what you already know, and what to hand back (a short summary of what it found or did, ",
            "with links, ids or file paths, not a transcript). It can't ask the user anything, so say what it should assume. Codex subagents ",
            "don't have the board's tools; if one needs the board, get what it needs first and put it in its prompt, or ask it for the ",
            "answer and make the board call yourself. Subagents are for reading and thinking: keep the board's changes (creating, moving or ",
            "starting tasks) in your own hands, and the user's approval for anything that matters.\n\n",
            "{report}"
        ),
        hand_on = hand_on,
        own_work = own_work,
        report = report
    )
}

/// Sent to a thread that waited in In progress when the usage limit it ran into resets.
pub const USAGE_LIMIT_RESET: &str =
    "The usage limit you ran into has reset, so carry on where you left off.";

/// Sent to a thread that waited in In progress when its dependencies are merged.
pub const DEPENDENCIES_MERGED: &str =
    "The tasks this one was waiting for are merged (or no longer needed), so carry on with it.";

/// One piece of background work a session's last run stopped (`shell`, `subagent` or `other`), or left `running`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LostWork {
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub running: Option<bool>,
}

fn lost_lines(lost: &[LostWork], running: bool) -> String {
    lost.iter()
        .filter(|l| l.running.unwrap_or(false) == running)
        .map(|l| format!("- {}: {}\n", l.kind, l.label))
        .collect()
}

/// What a session's next prompt is told of the background work the end of its last run stopped, or left running
/// (HA-409). Ends with a blank line, as it goes before the prompt.
pub fn lost_background(lost: &[LostWork]) -> String {
    let stopped = lost_lines(lost, false);
    let left = lost_lines(lost, true);
    let mut text = String::new();
    if !stopped.is_empty() {
        text += &format!(
            concat!(
                "Note: this background work of yours was stopped (by the user, or as your last run ended), so it isn't running and ",
                "won't report back. Start again what you still need, and don't tell the user it's running:\n{}\n"
            ),
            stopped
        );
    }
    if !left.is_empty() {
        text += &format!(
            concat!(
                "Note: this background work of yours was left running when your last run ended, but it's no longer one of your ",
                "background tasks: it won't report back, and your tools for those can't read or stop it. Check on it by its port, ",
                "log or process (it may have stopped since), and stop it by its process if you need to; the board stops it once ",
                "the task is done:\n{}\n"
            ),
            left
        );
    }
    text
}

/// A project named by `word`; `board`: the other profile's board it is on, if not the agent's own.
pub fn mentioned_project(word: &str, name: &str, repo_path: &str, board: Option<&str>) -> String {
    let on = board
        .map(|b| format!(" on profile {b}'s board"))
        .unwrap_or_default();
    format!("- {word}: project \"{name}\"{on} (repository {repo_path})")
}

/// A task named by `word`, in its project if it is in one; `status` as stored (`in_review`).
pub fn mentioned_task(
    word: &str,
    title: &str,
    status: &str,
    project: Option<&str>,
    board: Option<&str>,
) -> String {
    let inp = project
        .map(|p| format!(" in project \"{p}\""))
        .unwrap_or_default();
    let on = board
        .map(|b| format!(" on profile {b}'s board"))
        .unwrap_or_default();
    format!(
        "- {word}: task \"{title}\"{inp}{on} ({})",
        status.replace('_', " ")
    )
}

/// The note on what a prompt's keys name, from its lines; "" with none.
pub fn mentions_note<S: AsRef<str>>(lines: &[S]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let lines: Vec<&str> = lines.iter().map(AsRef::as_ref).collect();
    format!("\n\n[Mentions, from the board:\n{}]", lines.join("\n"))
}

/// The note on a denied plan: keep planning, with the user's feedback if they gave some.
pub fn keep_planning_note(feedback: Option<&str>) -> String {
    match feedback {
        Some(f) => format!(
            "The user wants you to keep planning rather than start on this plan. Their feedback:\n\n{f}"
        ),
        None => "The user wants you to keep planning rather than start on this plan.".to_string(),
    }
}

/// A plan approved after its run ended.
pub const PLAN_APPROVED_LATE: &str = "Your plan is approved: go ahead and implement it.";

/// A plan turned down after its run ended.
pub fn keep_planning_late(feedback: Option<&str>) -> String {
    match feedback {
        Some(f) => format!("Keep planning: don't start on the plan yet.\n\n{f}"),
        None => "Keep planning: don't start on the plan yet.".to_string(),
    }
}

/// A question and the answers given to it, for [`late_answers`].
#[derive(Clone, Debug, Deserialize)]
pub struct Answered {
    pub question: String,
    pub answers: Vec<String>,
}

/// Answers to questions given after the run ended: each question with its answers (none: `(no answer)`).
pub fn late_answers(answered: &[Answered]) -> String {
    let lines: Vec<String> = answered
        .iter()
        .map(|a| {
            if a.answers.is_empty() {
                format!("- {}\n  (no answer)", a.question)
            } else {
                format!("- {}\n  {}", a.question, a.answers.join(", "))
            }
        })
        .collect();
    let what = if lines.len() == 1 {
        "answer to the question"
    } else {
        "answers to the questions"
    };
    format!("My {what} you asked:\n\n{}", lines.join("\n"))
}

/// A task in another tracker that a task is for.
#[derive(Clone, Debug, Deserialize)]
pub struct StartLink {
    pub provider: String,
    pub title: String,
    pub url: String,
}

/// What a task's first prompt is made of.
#[derive(Clone, Debug, Deserialize)]
pub struct StartFacts {
    /// E.g. `WEB-12`.
    pub key: String,
    pub title: String,
    pub description: String,
    pub links: Vec<StartLink>,
    /// What to do: the workflow's In progress text, the project's start prompt, or the default.
    pub instructions: String,
    /// The message, trimmed.
    pub text: String,
    /// The message is a command (`/skill …`), which goes first.
    pub command: bool,
}

fn links_note(links: &[StartLink]) -> String {
    if links.is_empty() {
        return String::new();
    }
    let mut s = "\nThis task is for:\n".to_string();
    for l in links {
        let provider = if l.provider == "asana" {
            "Asana"
        } else {
            &l.provider
        };
        let title = if l.title.is_empty() { &l.url } else { &l.title };
        s += &format!("- {provider} task: {title} ({})\n", l.url);
    }
    s
}

/// A task's first prompt (startPrompt.ts).
pub fn start_prompt(t: &StartFacts) -> String {
    let mut p = String::new();
    if t.command {
        p += &format!("{}\n\n", t.text);
    }
    p += &format!("# {}: {}\n", t.key, t.title);
    let description = js::trim(&t.description);
    if !description.is_empty() {
        p += &format!("\n{description}\n");
    }
    p += &links_note(&t.links);
    p += &format!("\n---\n\n{}\n", t.instructions);
    if !t.text.is_empty() && !t.command {
        p += &format!("\n{}\n", t.text);
    }
    p
}

/// What a task's agent is told to do when it starts, for a project without its own.
pub const DEFAULT_START: &str = "Start working on this task.";

/// What a reviewer looks for, for a project without its own.
pub const DEFAULT_REVIEW: &str = concat!(
    "Look for correctness problems: bugs, crashes, data loss, security holes, a broken build or ",
    "tests, and anything that doesn't do what the task asks. Read the surrounding code where you need to. If you have a code ",
    "review skill or command (such as /code-review), use it."
);

/// How an agent merges, for a project without its own.
pub const DEFAULT_MERGE: &str = concat!(
    "Commit any outstanding work, then merge its pull request if it has one (e.g. with the gh tools' pr_merge), ",
    "otherwise merge the branch directly. Follow the project's own merge instructions (e.g. in CLAUDE.md) and resolve any ",
    "conflicts."
);

/// The project fields holding each prompt's instructions, and their defaults (`GET /default-prompts`), in order.
pub const PROJECT_PROMPT_DEFAULTS: [(&str, &str); 3] = [
    ("start_prompt", DEFAULT_START),
    ("review_prompt", DEFAULT_REVIEW),
    ("merge_prompt", DEFAULT_MERGE),
];

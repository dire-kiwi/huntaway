//! The prompt a run starts with (agents/prompts/start.ts).

use super::context::{PromptContext, PromptProject, ThreadKind, key_prefix};
use super::project::project_start;
use crate::js;
use crate::texts::common::{LostWork, StartFacts, lost_background, start_prompt};
use crate::texts::documents::{DocumentLabel, plan_command};

/// What a thread of `kind` is told to do when it starts: the workflow's In progress text, else its project's start
/// prompt for a code task, else the default.
pub fn start_instructions(
    kind: ThreadKind,
    project: Option<&PromptProject>,
    workflow_start: Option<&str>,
) -> String {
    match workflow_start {
        Some(w) => w.to_string(),
        None => project_start(if kind == ThreadKind::Code {
            project.and_then(|p| p.start_prompt.as_deref())
        } else {
            None
        }),
    }
}

/// Whether a message starts with a command, such as a skill (`/name`, or `/plugin:name`), rather than, say, a path.
pub fn is_slash_command(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('/') else {
        return false;
    };
    let name = rest.split(js::is_space).next().unwrap_or("");
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

/// `/plan [what to plan]`, a command the board handles itself: the rest of the message, if it is one; else None.
pub fn plan_rest(text: &str) -> Option<String> {
    let t = js::trim_start(text);
    let rest = t.strip_prefix("/plan")?;
    if rest.is_empty() || rest.starts_with(js::is_space) {
        Some(js::trim(rest).to_string())
    } else {
        None
    }
}

/// The lasting threads are conversations: their first prompt is the message.
fn is_conversation(kind: ThreadKind) -> bool {
    matches!(
        kind,
        ThreadKind::Assistant
            | ThreadKind::Routine
            | ThreadKind::PensRoot
            | ThreadKind::Pen
            | ThreadKind::Stack
            | ThreadKind::Learning
    )
}

/// A task's first prompt: the task, the instructions for starting, then any message it was started with; a message
/// that calls a skill goes first instead.
pub fn task_start_prompt(kind: ThreadKind, c: &PromptContext, message: &str) -> String {
    let text = js::trim(message);
    if is_conversation(kind) {
        return text.to_string();
    }
    start_prompt(&StartFacts {
        key: format!(
            "{}-{}",
            key_prefix(kind, c.task.group_name.as_deref(), c.project.as_ref()),
            c.task.number
        ),
        title: c.task.title.clone(),
        description: c.task.description.clone(),
        links: c.task.external_links.clone(),
        instructions: start_instructions(kind, c.project.as_ref(), c.workflow_start.as_deref()),
        text: text.to_string(),
        command: is_slash_command(text),
    })
}

/// `prompt` with the note of the background work its session's last run stopped in front of it, or after a command.
pub fn with_lost_note(lost: &[LostWork], session_goes_on: bool, prompt: &str) -> String {
    if lost.is_empty() || !session_goes_on {
        return prompt.to_string();
    }
    let said = lost_background(lost);
    if is_slash_command(prompt) {
        format!("{}\n\n{}", js::trim_end(prompt), js::trim_end(&said))
    } else {
        format!("{said}{prompt}")
    }
}

/// `preface` put in front of `prompt`, or after it when it's a command.
pub fn with_preface(preface: &str, prompt: &str) -> String {
    if preface.is_empty() {
        return prompt.to_string();
    }
    if is_slash_command(prompt) {
        format!("{}\n\n{}", js::trim_end(prompt), js::trim_end(preface))
    } else {
        format!("{preface}{prompt}")
    }
}

/// How many stopped pieces of background work the note lists, the latest.
pub const LOST_NOTE_ITEMS: usize = 10;

/// What a run's first prompt is made of, besides the context.
pub struct FirstPromptFacts<'a> {
    /// The message the run is started with.
    pub text: String,
    /// The background work its last run stopped, which it has not been told of.
    pub lost: Vec<LostWork>,
    /// The note on what the message names (`mentions_note`), worked out on `mentions_scanned`.
    pub mentions: Box<dyn Fn(&str) -> String + 'a>,
}

/// What `FirstPromptFacts::mentions` reads for keys: the description with a task's first prompt, else the message.
pub fn mentions_scanned(c: &PromptContext, text: &str) -> String {
    if c.task.session_id.is_none() {
        format!("{}\n{text}", c.task.description)
    } else {
        text.to_string()
    }
}

/// What a prompt run (not a `/compact`) of a thread is sent, as the launch builds it.
pub fn run_prompt(kind: ThreadKind, c: &PromptContext, facts: &FirstPromptFacts) -> String {
    let is_task = c.task.kind == "task";
    let plan = if is_task {
        plan_rest(&facts.text)
    } else {
        None
    };
    let plan_file = c.docs.iter().find(|(l, _)| *l == DocumentLabel::Plan);
    let text = match (&plan, plan_file) {
        (Some(rest), Some((_, file))) => plan_command(file, rest, true),
        _ => facts.text.clone(),
    };
    let mut prompt = if c.task.session_id.is_none() && is_task {
        task_start_prompt(kind, c, &text)
    } else {
        text.clone()
    };
    let from = facts.lost.len().saturating_sub(LOST_NOTE_ITEMS);
    prompt = with_lost_note(&facts.lost[from..], c.task.session_id.is_some(), &prompt);
    if is_task && plan.is_none() {
        let note = (facts.mentions)(&mentions_scanned(c, &text));
        if !note.is_empty() {
            prompt = js::trim_end(&prompt).to_string() + &note;
        }
    }
    prompt
}

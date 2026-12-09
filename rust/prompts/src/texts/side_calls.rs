//! What the board's side calls send a model besides their system prompts (`misc`'s titles and stack title): the
//! title refresh's input (agents/titles/text.ts `refreshInput`), a stack's levels (agents/stackTitles/text.ts
//! `stackInput`), and the prompt that starts a config's next usage window (agents/WindowPrompt.ts).

use serde::Deserialize;

use crate::js;

/// The window prompt's system prompt (`--system-prompt`).
pub const WINDOW_SYSTEM_PROMPT: &str = "Reply with only the word OK.";
/// What the window prompt sends on `claude`'s input.
pub const WINDOW_PROMPT: &str = "OK";

/// What of each message goes to the title model: so much of a message.
pub const MESSAGE_CHARS: usize = 1500;
/// So much of the end of what the agent said before it.
pub const AGENT_CHARS: usize = 300;
/// So much of the description.
pub const DESCRIPTION_CHARS: usize = 3000;
/// The user's latest so many messages.
pub const MESSAGES: usize = 30;

/// The first `n` characters of `s`, marked if cut.
fn head(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_string()
    }
}

/// The last `n` characters of `s`, marked if cut.
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    if count <= n {
        s.to_string()
    } else {
        format!("…{}", s.chars().skip(count - n).collect::<String>())
    }
}

/// A message sent to a running agent and not taken in yet (the contracts' `Steer`, the parts read here).
#[derive(Clone, Debug, Deserialize)]
pub struct Steering {
    pub text: String,
    pub from_agent: bool,
}

/// What of a task a title refresh reads.
#[derive(Clone, Debug, Deserialize)]
pub struct RefreshTask {
    pub title: String,
    pub description: String,
    /// Messages sent to the running agent and not taken in yet: the user's are those not `from_agent`.
    pub steering: Vec<Steering>,
    /// The user's parts of what is queued for its next run, joined with a blank line.
    pub queued_user_text: Option<String>,
}

/// What a title refresh asks the model about: the task's title and description, and the user's own messages
/// (`replies`: what the agent said before each, and the message, oldest first, after `earlier` left out), with those
/// still waiting for its agent at the end, after what the agent has said `since` the last of the others.
pub fn refresh_input(
    task: &RefreshTask,
    replies: &[(Option<String>, String)],
    since: Option<&str>,
    earlier: i64,
) -> String {
    let mut all: Vec<(Option<String>, String)> = replies.to_vec();
    let mut pending: Vec<&str> = task
        .steering
        .iter()
        .filter(|s| !s.from_agent)
        .map(|s| s.text.as_str())
        .collect();
    if let Some(q) = &task.queued_user_text {
        pending.push(q);
    }
    let mut said_since = since.map(str::to_string);
    for text in pending.into_iter().filter(|t| !js::trim(t).is_empty()) {
        all.push((said_since.take(), text.to_string()));
    }
    // A message sent again with nothing from the agent in between is the same message.
    let mut messages: Vec<(Option<String>, String)> = Vec::new();
    for m in all {
        if let Some(prev) = messages.last()
            && m.0.is_none()
            && js::trim(&prev.1) == js::trim(&m.1)
        {
            continue;
        }
        messages.push(m);
    }
    let mut out = format!(
        "<title>{}</title>\n\n<task>\n{}\n</task>\n",
        js::trim(&task.title),
        head(js::trim(&task.description), DESCRIPTION_CHARS)
    );
    let skip = messages.len().saturating_sub(MESSAGES);
    let left_out = skip as i64 + earlier;
    if left_out > 0 {
        out += &format!("\n({left_out} earlier messages left out)\n");
    }
    for (said, text) in &messages[skip..] {
        out += "\n<message>\n";
        let s = said.as_deref().map(js::trim).unwrap_or("");
        if !s.is_empty() {
            out += &format!("<agent>{}</agent>\n", tail(s, AGENT_CHARS));
        }
        out += &format!("{}\n</message>\n", head(js::trim(text), MESSAGE_CHARS));
    }
    out
}

/// What of each stack level goes to the stack title model.
pub const STACK_DESCRIPTION_CHARS: usize = 1000;
/// And how many levels.
pub const STACK_LEVELS: usize = 30;

/// A level of a stack as the stack title model is sent it, in landing order.
#[derive(Clone, Debug, Deserialize)]
pub struct StackInputLevel {
    pub title: String,
    pub description: String,
    /// The number (from 1, in this list) of the level it lands after (`stackedBelow`), if that is one of the list.
    pub lands_after: Option<usize>,
}

/// What a stack's title and description are written from: its levels in landing order, each marked with the level it
/// lands after when that isn't the one before it.
pub fn stack_input(levels: &[StackInputLevel]) -> String {
    let mut out = "<stack>\n".to_string();
    if levels.len() > STACK_LEVELS {
        out += &format!("({} later tasks left out)\n", levels.len() - STACK_LEVELS);
    }
    for (i, t) in levels.iter().take(STACK_LEVELS).enumerate() {
        let after = if i > 0 { t.lands_after } else { None };
        let mark = match after {
            Some(a) if a != i => format!(" lands_after=\"{a}\""),
            _ => String::new(),
        };
        out += &format!(
            "<task n=\"{}\"{mark}>\n<title>{}</title>\n",
            i + 1,
            js::trim(&t.title)
        );
        let d = js::trim(&t.description);
        if !d.is_empty() {
            out += &format!(
                "<description>\n{}\n</description>\n",
                head(d, STACK_DESCRIPTION_CHARS)
            );
        }
        out += "</task>\n";
    }
    out + "</stack>"
}

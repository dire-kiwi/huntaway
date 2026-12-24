//! What an agent is asked: a task's first prompt, and what goes with each message.

use std::sync::LazyLock;

use regex::Regex;

use super::{Files, key_of, text_in};
use crate::contract::types::{Project, Task, TaskKind};
use crate::platform::text::some;
use crate::prompts::lost_background::{LostWork, lost_background};
use crate::prompts::plan_command::plan_command;
use crate::prompts::project_defaults::DEFAULT_START;
use crate::prompts::start_prompt::{StartFacts, StartLink, start_prompt};
use crate::tasks::kind::Thread;

/// How much of the lost background work the agent is told of.
const LOST_ITEMS: usize = 10;

pub fn is_slash_command(text: &str) -> bool {
    static COMMAND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/[A-Za-z0-9\-_:.]+(\s|$)").expect("a pattern"));
    COMMAND.is_match(text)
}

/// What follows `/plan`, when that is what a message starts with.
pub fn plan_rest(text: &str) -> Option<&str> {
    let rest = text.trim_start().strip_prefix("/plan")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

fn is_conversation(kind: Thread) -> bool {
    matches!(kind, Thread::Assistant | Thread::Routine | Thread::PensRoot | Thread::Pen | Thread::Stack | Thread::Learning)
}

pub fn instructions(kind: Thread, project: Option<&Project>, workflow: Option<String>) -> String {
    let own = project.filter(|_| kind == Thread::Code).and_then(|p| p.start_prompt.as_deref()).and_then(some);
    workflow.or(own).unwrap_or_else(|| DEFAULT_START.to_owned())
}

fn first(kind: Thread, task: &Task, project: Option<&Project>, workflow: Option<String>, message: &str) -> String {
    let text = message.trim().to_owned();
    if is_conversation(kind) {
        return text;
    }
    let link = |l: &crate::contract::types::ExternalLink| StartLink { provider: l.provider.clone(), title: l.title.clone(), url: l.url.clone() };
    start_prompt(&StartFacts {
        key: key_of(kind, task, project, task.number),
        title: task.title.clone(),
        description: task.description.clone(),
        links: task.external_links.iter().map(link).collect(),
        instructions: instructions(kind, project, workflow),
        command: is_slash_command(&text),
        text,
    })
}

/// Puts something before a prompt, or after it when it is a command, which has to come first.
pub fn with_preface(preface: &str, prompt: &str) -> String {
    match preface {
        "" => prompt.to_owned(),
        _ if is_slash_command(prompt) => format!("{}\n\n{}", prompt.trim_end(), preface.trim_end()),
        _ => format!("{preface}{prompt}"),
    }
}

/// What mentions are looked for in: a task's description too, when it starts.
pub fn scanned(task: &Task, text: &str) -> String {
    if task.session_id.is_none() { format!("{}\n{text}", task.description) } else { text.to_owned() }
}

pub struct Facts<'a> {
    pub kind: Thread,
    pub task: &'a Task,
    pub project: Option<&'a Project>,
    pub docs: &'a Files,
    pub workflow: Option<String>,
    pub lost: &'a [LostWork],
}

/// A run's first prompt; `mentions` is the note on what a text names.
pub fn run_prompt(f: Facts<'_>, text: &str, mentions: impl FnOnce(&str) -> String) -> String {
    let is_task = f.task.kind == TaskKind::Task;
    let goes_on = f.task.session_id.is_some();
    let plan = plan_rest(text).filter(|_| is_task);
    let text = match (plan, text_in(f.docs, "plan")) {
        (Some(rest), Some(file)) => plan_command(file, &rest.to_owned(), true),
        _ => text.to_owned(),
    };
    let mut prompt = if !goes_on && is_task { first(f.kind, f.task, f.project, f.workflow, &text) } else { text.clone() };
    if goes_on && !f.lost.is_empty() {
        let last = f.lost[f.lost.len().saturating_sub(LOST_ITEMS)..].to_vec();
        prompt = with_preface(&lost_background(&last), &prompt);
    }
    let note = if is_task && plan.is_none() { mentions(&scanned(f.task, &text)) } else { String::new() };
    if note.is_empty() { prompt } else { format!("{}{note}", prompt.trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::lanes::tests::task;

    #[test]
    fn a_command_is_told_from_a_path() {
        assert!(is_slash_command("/review it") && is_slash_command("/plugin:do.it-now"));
        assert!(!is_slash_command("/home/me is full") && !is_slash_command("a /review") && !is_slash_command("/ x"));
        assert_eq!((plan_rest(" /plan  the move "), plan_rest("/plan"), plan_rest("/planning"), plan_rest("plan")), (Some("the move"), Some(""), None, None));
        assert_eq!(with_preface("Before.\n\n", "/go on "), "/go on\n\nBefore.");
        assert_eq!(with_preface("Before.\n\n", "Go on"), "Before.\n\nGo on");
    }

    fn told(task: &Task, text: &str, docs: &Files, lost: &[LostWork]) -> String {
        run_prompt(Facts { kind: Thread::Code, task, project: None, docs, workflow: None, lost }, text, |s| format!(" [{}]", s.trim()))
    }

    #[test]
    fn a_first_prompt_has_the_task_in_it() {
        let mut t = task("a");
        (t.title, t.description, t.number) = ("Fix it".into(), "See HE-2".into(), 7);
        let first = told(&t, "Hello", &vec![], &[]);
        assert!(first.contains("Fix it") && first.contains("T-7") && first.contains("Hello") && first.ends_with(" [See HE-2\nHello]"), "{first}");
        t.session_id = Some("s".into());
        let lost = [LostWork { kind: "shell".into(), label: "npm test".into(), running: None }];
        let next = told(&t, "Go on", &vec![], &lost);
        assert!(next.contains("npm test") && next.ends_with("Go on [Go on]"), "{next}");
        let docs = vec![("plan".to_owned(), "/d/plan.html".to_owned())];
        let plan = told(&t, "/plan the move", &docs, &[]);
        assert!(plan.contains("What to plan: the move") && !plan.contains('['), "{plan}");
    }
}

//! The commands and skills a message can start with (`useSkillMenu` in apps/web/src/components/task/SkillMenu.tsx).

use serde::Deserialize;

use crate::logic::turns::has_turns;
use crate::model::Task;

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Skill {
    pub name: String,
    pub description: String,
}

/// What `tasks.skills` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Skills {
    pub agent: String,
    pub skills: Vec<Skill>,
    pub output_styles: Vec<Skill>,
    pub output_style: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Skill,
    /// A command of the board's own.
    Builtin,
    Style {
        current: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub about: String,
    /// `/`, or `$` for Codex's skills.
    pub prefix: char,
    pub kind: Kind,
    pub args: &'static str,
}

impl Entry {
    pub fn command(&self) -> String {
        format!("{}{}", self.prefix, self.name)
    }

    /// What is written when it is picked. `/rewind` opens its dialog instead.
    pub fn written(&self) -> String {
        if matches!(self.kind, Kind::Style { .. }) { format!("/{STYLE} {}", self.name) } else { format!("{} ", self.command()) }
    }
}

const STYLE: &str = "output-style";
pub const REWIND: &str = "rewind";

/// What a message that is being written asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// A command: its first letter and what of it is written.
    Command(char, String),
    /// One of the output styles, by what of its name is written.
    Style(String),
}

/// Whether `text` starts a command, for an agent of the kind `agent`, once that is known.
pub fn asked(text: &str, agent: Option<&str>) -> Option<Asked> {
    let said = text.trim_start();
    let dollars = !matches!(agent, Some("claude" | "acp"));
    let first = said.chars().next()?;
    let rest = &said[first.len_utf8()..];
    if (first == '/' || (first == '$' && dollars)) && !rest.contains(char::is_whitespace) {
        return Some(Asked::Command(first, rest.to_lowercase()));
    }
    let arg = said.strip_prefix('/')?.strip_prefix(STYLE)?;
    let name = arg.trim_start();
    let styles = !matches!(agent, Some("codex" | "acp"));
    (styles && arg.len() > name.len() && !name.contains(char::is_whitespace)).then(|| Asked::Style(name.to_lowercase()))
}

fn commands(task: &Task, of: Option<&Skills>) -> Vec<Entry> {
    let agent = of.map(|s| s.agent.as_str());
    let own = |name: &str, about: String, args: &'static str| Entry { name: name.into(), about, prefix: '/', kind: Kind::Builtin, args };
    let mut all = Vec::new();
    if agent != Some("acp") {
        let about =
            if task.session_id.is_some() { "Summarise the conversation so far to free up context" } else { "Nothing to compact until the agent has started" };
        all.push(own("compact", about.into(), "[instructions]"));
    }
    if task.kind == "task" {
        all.push(own("plan", "Publish a plan with docs and go over it with you before the work".into(), "[what to plan]"));
    }
    let about = if task.running {
        "Stop the agent first: then start a new conversation with it, keeping this thread"
    } else {
        "Start a new conversation with the agent, keeping this thread"
    };
    all.push(own("new", about.into(), "[first message]"));
    if has_turns(task) {
        let about = if task.running {
            "Stop the agent first: then go back to before one of your messages, to reword it"
        } else {
            "Go back to before one of your messages, to reword it and send it again"
        };
        all.push(own(REWIND, about.into(), ""));
    }
    if !matches!(agent, Some("codex" | "acp")) {
        let now = now_style(task, of).map_or_else(String::new, |s| format!(" (now {s})"));
        all.push(own(STYLE, format!("How the agent writes its replies{now}"), "[style]"));
    }
    let prefix = if agent == Some("codex") { '$' } else { '/' };
    let theirs = of.into_iter().flat_map(|s| &s.skills).map(|s| Entry { prefix, ..entry(s, Kind::Skill) });
    let theirs: Vec<Entry> = theirs.filter(|s| !all.iter().any(|b| b.command() == s.command())).collect();
    all.extend(theirs);
    all
}

fn entry(s: &Skill, kind: Kind) -> Entry {
    Entry { name: s.name.clone(), about: s.description.clone(), prefix: '/', kind, args: "[arguments]" }
}

fn now_style<'a>(task: &'a Task, of: Option<&'a Skills>) -> Option<&'a str> {
    task.output_style.as_deref().or_else(|| of?.output_style.as_deref())
}

/// What there is of what is asked for; those that start with it come first.
pub fn entries(task: &Task, of: Option<&Skills>, asked: &Asked) -> Vec<Entry> {
    let (mut all, q) = match asked {
        Asked::Style(q) => {
            let now = now_style(task, of);
            let styles = of.into_iter().flat_map(|s| &s.output_styles);
            (styles.map(|s| entry(s, Kind::Style { current: now == Some(&s.name) })).collect::<Vec<_>>(), q)
        }
        Asked::Command(first, q) => {
            let mut all = commands(task, of);
            all.retain(|e| *first == '/' || e.kind != Kind::Builtin);
            (all, q)
        }
    };
    all.retain(|e| e.name.to_lowercase().contains(q.as_str()));
    all.sort_by_key(|e| !e.name.to_lowercase().starts_with(q.as_str()));
    all
}

/// The command `text` starts with, to say what comes after it.
pub fn hint(task: &Task, of: Option<&Skills>, text: &str) -> Option<Entry> {
    let command = text.split_whitespace().next().filter(|c| c.len() > 1)?;
    commands(task, of).into_iter().find(|e| e.command() == command)
}

/// Whether Enter sends `text` rather than picks `e`, for it is all there.
pub fn is_written(e: &Entry, text: &str) -> bool {
    match e.kind {
        Kind::Style { .. } => text.split_whitespace().nth(1) == Some(&e.name),
        _ => text.split_whitespace().next() == Some(&e.command()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn task() -> Task {
        serde_json::from_value(json!({ "kind": "task", "use_worktree": true, "session_id": "s", "output_style": "Terse" })).unwrap()
    }

    fn skills(agent: &str) -> Skills {
        let skill = |name: &str| json!({ "name": name, "description": "" });
        serde_json::from_value(json!({ "agent": agent, "skills": [skill("deploy"), skill("plan")], "output_styles": [skill("default"), skill("Terse")] }))
            .unwrap()
    }

    fn names(text: &str, agent: &str) -> Vec<String> {
        let of = skills(agent);
        let asked = asked(text, Some(agent)).unwrap();
        entries(&task(), Some(&of), &asked).iter().map(Entry::command).collect()
    }

    #[test]
    fn a_slash_offers_the_boards_commands_and_the_agents_skills() {
        assert_eq!(names("/", "claude"), ["/compact", "/plan", "/new", "/rewind", "/output-style", "/deploy"]);
        assert_eq!(names(" /pl", "claude"), ["/plan", "/deploy"], "what starts with it is first");
        assert_eq!(names("/", "codex"), ["/compact", "/plan", "/new", "/rewind", "$deploy", "$plan"]);
        assert_eq!(names("$pl", "codex"), ["$plan", "$deploy"]);
        assert_eq!(names("/", "acp"), ["/plan", "/new", "/rewind", "/deploy"]);
        assert_eq!((asked("$a", Some("claude")), asked("/a b", None), asked("a /b", None), asked("", None)), (None, None, None, None));
    }

    #[test]
    fn an_output_style_is_picked_after_its_command() {
        let of = skills("claude");
        assert_eq!(asked("/output-style ", Some("codex")), None);
        let all = entries(&task(), Some(&of), &asked("/output-style T", None).unwrap());
        let now = |e: &Entry| (e.written(), e.kind);
        assert_eq!(
            all.iter().map(now).collect::<Vec<_>>(),
            [("/output-style Terse".into(), Kind::Style { current: true }), ("/output-style default".into(), Kind::Style { current: false })]
        );
        assert!(is_written(&all[0], "/output-style Terse") && !is_written(&all[1], "/output-style T"));
    }

    #[test]
    fn a_whole_command_says_what_comes_after_it() {
        let of = skills("claude");
        let said = |text: &str| hint(&task(), Some(&of), text).map(|e| (e.command(), e.args));
        assert_eq!(said("/deploy the site"), Some(("/deploy".into(), "[arguments]")));
        assert_eq!((said("/plan "), said("/nothing"), said("/")), (Some(("/plan".into(), "[what to plan]")), None, None));
    }
}

//! The tasks and projects a message names by their keys, told to the agent it goes to.

use std::sync::LazyLock;

use regex::Regex;
use rusqlite::Connection;

use crate::contract::types::{Profile, Project, Task};
use crate::error::Res;
use crate::prompts::mentions::{MentionedProjectProject, MentionedTaskTask, mentioned_project, mentioned_task, mentions_note};
use crate::tasks::repo::{self, Family};
use crate::{profiles, projects};

/// The most of them that are told.
const MOST: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub word: String,
    /// The board it is said to be of.
    pub on: Option<String>,
    pub key: String,
    pub number: Option<i64>,
}

pub fn keys(text: &str) -> Vec<Key> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_.:-]+").expect("a pattern"));
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:([A-Za-z0-9_.-]+):)?([A-Z][A-Z0-9]*)(?:-([0-9]+))?$").expect("a pattern"));
    let mut out: Vec<Key> = vec![];
    for m in WORD.find_iter(text) {
        let word = m.as_str().trim_end_matches(['.', ':', '-']);
        // Part of a path, a link, an address or a tag.
        let part = text[..m.start()].ends_with(['/', '@', '#', '!', '^', '\\']) || text[m.end()..].starts_with('/');
        let Some(found) = KEY.captures(word).filter(|_| !part && !out.iter().any(|k| k.word == word)) else { continue };
        let text = |n: usize| found.get(n).map(|x| x.as_str().to_owned());
        out.push(Key { word: word.into(), on: text(1), key: text(2).unwrap_or_default(), number: text(3).and_then(|n| n.parse().ok()) });
    }
    out
}

/// Whether a profile lets another's agents use its board.
pub fn grants(profile: &Profile, name: &str) -> bool {
    profile.name == name || profile.agent_access.iter().any(|n| n == "*" || n == name)
}

fn describe(c: &Connection, task: &Task, all: &[Profile], k: &Key) -> Res<Option<String>> {
    let Some(own) = all.iter().find(|p| p.id == task.profile_id) else { return Ok(None) };
    let open = |p: &&Profile, name: &String| (p.name == *name || p.id == *name) && (p.id == own.id || grants(p, &own.name));
    let on = k.on.as_ref().map_or(Some(own), |name| all.iter().find(|p| open(p, name)));
    let Some(on) = on else { return Ok(None) };
    let project: Option<Project> = projects::repo::of_profile(c, &on.id)?.into_iter().find(|p| p.key == k.key && p.archived_at.is_none());
    let board = (on.id != own.id).then(|| on.name.clone());
    let Some(n) = k.number else {
        let said = |p: Project| mentioned_project(&k.word, &MentionedProjectProject { name: p.name, repo_path: p.repo_path }, &board);
        return Ok(project.map(said));
    };
    let found = match &project {
        Some(p) => repo::by_number(c, &p.id, n)?,
        None if k.key == "S" => repo::projectless_by_number(c, &on.id, Family::Scratch, n)?,
        None => None,
    };
    let said = |t: Task| {
        let of = MentionedTaskTask { title: t.title, status: t.status.as_str().into() };
        mentioned_task(&k.word, &of, &project.map(|p| p.name), &board)
    };
    Ok(found.filter(|t| t.id != task.id).map(said))
}

/// What a text for a task's agent names, as a note after it; nothing when it names nothing the agent can use.
pub fn note(c: &Connection, task: &Task, text: &str) -> Res<String> {
    let keys = keys(text);
    if keys.is_empty() {
        return Ok(String::new());
    }
    let all = profiles::all(c)?;
    let mut lines = vec![];
    for k in &keys {
        lines.extend(describe(c, task, &all, k)?);
        if lines.len() == MOST {
            break;
        }
    }
    Ok(mentions_note(&lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_found_in_words() {
        let words = |text: &str| keys(text).into_iter().map(|k| k.word).collect::<Vec<_>>();
        assert_eq!(words("See HE-12, work:SD-3. And HE-12 again; API too"), ["HE-12", "work:SD-3", "API"]);
        assert!(words("https://x.dev/HE-1 @HE-2 #HE-3 HE-4/files lower-5 a_B").is_empty());
        let k = &keys("my.board:AB-7:")[0];
        assert_eq!((k.on.as_deref(), k.key.as_str(), k.number), (Some("my.board"), "AB", Some(7)));
    }
}

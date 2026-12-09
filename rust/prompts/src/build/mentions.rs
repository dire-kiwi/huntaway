//! What a prompt is told of the projects and tasks it names by key (HA-400; agents/prompts/mentions.ts).

use serde::Deserialize;

use super::context::{PromptProfileAccess, grants};
use crate::texts::common::{mentioned_project, mentioned_task, mentions_note as note};

/// No more than this many are described.
const MOST: usize = 12;

/// A key in a prompt: the profile it is qualified with (by name or id), the project's key or `S`, and the task's
/// number.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionKey {
    pub word: String,
    pub qualifier: Option<String>,
    pub key: String,
    /// JavaScript's `Number(digits)`.
    pub number: Option<f64>,
}

/// A character of `REF_WORD` (`[\w.:-]`, ASCII as JavaScript's `\w` is).
fn ref_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')
}

/// `KEY_LIKE`: `^(?:([\w.-]+):)?([A-Z][A-Z0-9]*)(?:-(\d+))?$`.
fn key_like(word: &str) -> Option<(Option<&str>, &str, Option<&str>)> {
    let (qualifier, rest) = match word.split_once(':') {
        Some((q, rest)) => {
            if q.is_empty()
                || !q
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
            {
                return None;
            }
            (Some(q), rest)
        }
        None => (None, word),
    };
    let (key, number) = match rest.split_once('-') {
        Some((k, n)) => {
            if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (k, Some(n))
        }
        None => (rest, None),
    };
    let mut chars = key.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_uppercase()) {
        return None;
    }
    if !chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
        return None;
    }
    Some((qualifier, key, number))
}

/// The words of `text` that could be keys, each once: not part of a path, an address or another token (`#HA-12`).
pub fn mention_keys(text: &str) -> Vec<MentionKey> {
    let mut out: Vec<MentionKey> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let c = text[i..].chars().next().unwrap_or_default();
        if !ref_char(c) {
            i += c.len_utf8();
            continue;
        }
        let start = i;
        while i < text.len()
            && text.as_bytes()[i].is_ascii()
            && ref_char(text.as_bytes()[i] as char)
        {
            i += 1;
        }
        let m = &text[start..i];
        let word = m.trim_end_matches(['.', ':', '-']);
        let before = text[..start].chars().next_back();
        let after = text[i..].chars().next();
        let Some((qualifier, key, number)) = key_like(word) else {
            continue;
        };
        if before.is_some_and(|b| matches!(b, '/' | '@' | '#' | '!' | '^' | '\\'))
            || after == Some('/')
        {
            continue;
        }
        if out.iter().any(|k| k.word == word) {
            continue;
        }
        out.push(MentionKey {
            word: word.to_string(),
            qualifier: qualifier.map(str::to_string),
            key: key.to_string(),
            number: number.map(|n| n.parse::<f64>().unwrap_or(f64::NAN)),
        });
    }
    out
}

/// A project a key may name.
#[derive(Clone, Debug, Deserialize)]
pub struct MentionProject {
    pub id: String,
    pub profile_id: String,
    pub key: String,
    pub name: String,
    pub repo_path: String,
    pub archived_at: Option<String>,
}

/// A task a key may name: a project's task, or a scratch task or pens thread in no project (`S-<n>`).
#[derive(Clone, Debug, Deserialize)]
pub struct MentionTask {
    pub id: String,
    pub profile_id: String,
    pub project_id: Option<String>,
    pub number: i64,
    pub title: String,
    pub status: String,
}

/// What the keys may name: every profile, their projects, and the tasks with the numbers the keys give.
#[derive(Clone, Debug, Deserialize)]
pub struct MentionBoard {
    pub profiles: Vec<PromptProfileAccess>,
    pub projects: Vec<MentionProject>,
    pub tasks: Vec<MentionTask>,
}

/// The task a note is for: its id and profile.
#[derive(Clone, Debug, Deserialize)]
pub struct MentionFor {
    pub id: String,
    pub profile_id: String,
}

fn describe(task: &MentionFor, board: &MentionBoard, m: &MentionKey) -> Option<String> {
    let own = board.profiles.iter().find(|p| p.id == task.profile_id)?;
    // A key alone is on the profile's own board; another profile's is qualified, and has to let its agents in.
    let on = match &m.qualifier {
        None => own,
        Some(q) => board
            .profiles
            .iter()
            .find(|p| (&p.name == q || &p.id == q) && (p.id == own.id || grants(p, &own.name)))?,
    };
    let project = board
        .projects
        .iter()
        .find(|p| p.profile_id == on.id && p.key == m.key && p.archived_at.is_none());
    let where_ = if on.id == own.id {
        None
    } else {
        Some(on.name.as_str())
    };
    let Some(number) = m.number else {
        return project.map(|p| mentioned_project(&m.word, &p.name, &p.repo_path, where_));
    };
    let t =
        match project {
            Some(p) => board.tasks.iter().find(|x| {
                x.project_id.as_deref() == Some(p.id.as_str()) && x.number as f64 == number
            }),
            None if m.key == "S" => board.tasks.iter().find(|x| {
                x.project_id.is_none() && x.profile_id == on.id && x.number as f64 == number
            }),
            None => None,
        }?;
    if t.id == task.id {
        return None;
    }
    Some(mentioned_task(
        &m.word,
        &t.title,
        &t.status,
        project.map(|p| p.name.as_str()),
        where_,
    ))
}

/// The note that follows a prompt whose `text` names projects or tasks by key, or "" when it names none.
pub fn mentions_note(task: &MentionFor, text: &str, board: &MentionBoard) -> String {
    let lines: Vec<String> = mention_keys(text)
        .iter()
        .filter_map(|m| describe(task, board, m))
        .take(MOST)
        .collect();
    note(&lines)
}

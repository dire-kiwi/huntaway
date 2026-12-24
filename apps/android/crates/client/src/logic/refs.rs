//! Projects and tasks named in what is written to an agent: `@` offers them, and a key that names one is shown to be
//! understood (apps/web/src/refCompletion.ts).

use std::collections::HashMap;

use crate::api::Board;
use crate::model::{Profile, Status, Task};

#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
    /// It is a project rather than a task.
    pub project: bool,
    /// What is written: the key, with the profile before it when that is another's board.
    pub value: String,
    pub key: String,
    pub title: String,
    /// The project a task is in, by its key and its name.
    pub of: Option<(String, String)>,
    pub status: Option<Status>,
    pub own: bool,
    pub profile: String,
    pub updated: String,
    pub id: String,
}

struct Seen<'a> {
    profile: &'a Profile,
    own: bool,
}

impl Seen<'_> {
    fn qualify(&self, key: &str) -> String {
        let name = &self.profile.name;
        let plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
        if self.own { key.to_owned() } else { format!("{}:{key}", if plain { name } else { &self.profile.id }) }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The boards the agents of a profile can use: its own on every host, and those that let them in.
fn boards<'a>(board: &'a Board, host: &str, profile: &str) -> Vec<Seen<'a>> {
    let Some(me) = board.profiles.iter().find(|p| p.host_id == host && p.id == profile) else { return Vec::new() };
    let lets_in = |p: &Profile| p.agent_access.iter().any(|n| n == "*" || same(n, &me.name));
    let all = board.profiles.iter().map(|p| Seen { profile: p, own: same(&p.name, &me.name) });
    all.filter(|s| s.own || lets_in(s.profile)).collect()
}

/// What an agent of the profile `profile` on `host` can be told of.
pub fn refs(board: &Board, host: &str, profile: &str) -> Vec<Ref> {
    let boards = boards(board, host, profile);
    let seen = |host: &str, id: &str| boards.iter().find(|b| b.profile.host_id == host && b.profile.id == id);
    let projects: Vec<_> = board.projects.iter().filter_map(|p| Some((p, seen(&p.host_id, &p.profile_id)?))).collect();
    let mut all: Vec<Ref> = projects
        .iter()
        .map(|(p, b)| Ref {
            project: true,
            value: b.qualify(&p.key),
            key: p.key.clone(),
            title: p.name.clone(),
            of: None,
            status: None,
            own: b.own,
            profile: b.profile.name.clone(),
            updated: String::new(),
            id: format!("{}:{}", p.host_id, p.id),
        })
        .collect();
    let assistants = |t: &Task| matches!(t.task_type.as_deref(), Some("assistant" | "routine"));
    all.extend(board.tasks.values().filter_map(|t| {
        let b = seen(&t.host_id, &t.profile_id).filter(|b| t.kind == "task" && (b.own || !assistants(t)))?;
        let of = t.project_id.as_ref().map(|id| projects.iter().find(|(p, _)| p.host_id == t.host_id && p.id == *id));
        // A project that isn't theirs has no tasks for them.
        let of = if let Some(found) = of { Some(found?.0) } else { None };
        Some(Ref {
            project: false,
            value: b.qualify(&t.key),
            key: t.key.clone(),
            title: t.title.clone(),
            of: of.map(|p| (p.key.clone(), p.name.clone())),
            status: Some(t.status),
            own: b.own,
            profile: b.profile.name.clone(),
            updated: t.updated_at.clone(),
            id: format!("{}:{}", t.host_id, t.id),
        })
    }));
    all
}

/// How well `q` finds it: 0 is its key, 1 the start of a word of it, 2 somewhere in it.
fn tier(it: &Ref, q: &str) -> Option<u8> {
    if q.is_empty() {
        return Some(1);
    }
    let keys = [it.key.to_lowercase(), it.value.to_lowercase()];
    if keys.iter().any(|k| k == q) {
        return Some(0);
    }
    let (of_key, of_name) = it.of.as_ref().map_or(("", ""), |(k, n)| (k, n));
    let rest = [&it.title, of_key, of_name, &it.profile].map(str::to_lowercase);
    let mut texts = keys.iter().chain(&rest);
    let starts = |t: &String| t.starts_with(q) || t.split(|c: char| c.is_whitespace() || "/._:-".contains(c)).any(|w| w.starts_with(q));
    if texts.clone().any(starts) {
        return Some(1);
    }
    texts.any(|t| t.contains(q)).then_some(2)
}

/// The refs that `query` finds, the likeliest first.
pub fn matches(all: Vec<Ref>, query: &str, most: usize) -> Vec<Ref> {
    let q = query.to_lowercase();
    let rank = |r: &Ref| {
        if r.project {
            0
        } else if r.status == Some(Status::Done) {
            2
        } else {
            1
        }
    };
    let mut found: Vec<(u8, Ref)> = all.into_iter().filter_map(|r| Some((tier(&r, &q)?, r))).collect();
    found.sort_by(|(ta, a), (tb, b)| ta.cmp(tb).then(b.own.cmp(&a.own)).then(rank(a).cmp(&rank(b))).then(b.updated.cmp(&a.updated)).then(a.key.cmp(&b.key)));
    found.truncate(most);
    found.into_iter().map(|(_, r)| r).collect()
}

fn in_ref(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')
}

/// An `@` being typed: where it and the word after it are, and the word up to the caret.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Typed {
    pub start: usize,
    pub end: usize,
    pub query: String,
}

pub fn typed(text: &str, caret: usize) -> Option<Typed> {
    let (before, after) = text.split_at_checked(caret)?;
    let start = before.trim_end_matches(in_ref).strip_suffix('@')?.len();
    let opens = text[..start].chars().next_back().is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\''));
    let rest = after.len() - after.trim_start_matches(in_ref).len();
    opens.then(|| Typed { start, end: caret + rest, query: before[start + 1..].to_owned() })
}

/// The text with `value` in the place of what was typed, and where the caret goes.
pub fn put(text: &str, at: &Typed, value: &str) -> (String, usize) {
    let after = &text[at.end..];
    let space = if after.starts_with([' ', '\t']) { "" } else { " " };
    (format!("{}{value}{space}{after}", &text[..at.start]), at.start + value.len() + 1)
}

/// The words of `text` that look like the key of a project or a task, once each.
fn words(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find(in_ref).map(|i| at + i) {
        let whole = &text[start..];
        let whole = &whole[..whole.len() - whole.trim_start_matches(in_ref).len()];
        at = start + whole.len();
        let word = whole.trim_end_matches(['.', ':', '-']);
        let (name, number) = word.rsplit(':').next().map(|w| w.split_once('-').map_or((w, None), |(n, d)| (n, Some(d)))).unwrap_or_default();
        let named = name.starts_with(|c: char| c.is_ascii_uppercase()) && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        let numbered = number.is_none_or(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
        let inside = text[..start].ends_with(['/', '@', '#', '!', '^', '\\']) || text[at..].starts_with('/');
        if named && numbered && !inside && !found.contains(&word) {
            found.push(word);
        }
    }
    found
}

pub fn may_mention(text: &str) -> bool {
    !words(text).is_empty()
}

/// What `text` names of `all`, once each.
pub fn mentions(text: &str, all: Vec<Ref>) -> Vec<Ref> {
    let mut by_value: HashMap<String, Ref> = HashMap::new();
    for r in all {
        by_value.entry(r.value.clone()).or_insert(r);
    }
    words(text).into_iter().filter_map(|w| by_value.remove(w)).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;

    fn board() -> Board {
        let task = |id: &str, more: serde_json::Value| {
            let mut t = json!({ "host_id": "h", "profile_id": "p", "id": id, "kind": "task", "status": "todo", "updated_at": "2026-01-01" });
            t.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            (("h".to_owned(), id.to_owned()), Arc::new(serde_json::from_value(t).unwrap()))
        };
        Board {
            profiles: serde_json::from_value(json!([
                { "host_id": "h", "id": "p", "name": "Home" }, { "host_id": "h", "id": "w", "name": "The work", "agent_access": ["home"] },
                { "host_id": "h", "id": "x", "name": "Closed" },
            ]))
            .unwrap(),
            projects: serde_json::from_value(json!([
                { "host_id": "h", "id": "1", "profile_id": "p", "key": "HE", "name": "Huntaway" }, { "host_id": "h", "id": "2", "profile_id": "w", "key": "SD", "name": "Site deploy" },
                { "host_id": "h", "id": "3", "profile_id": "x", "key": "NO", "name": "Nothing" },
            ]))
            .unwrap(),
            tasks: [
                task("a", json!({ "project_id": "1", "key": "HE-1", "title": "Port the board" })),
                task("b", json!({ "project_id": "1", "key": "HE-12", "title": "Deploy it", "updated_at": "2026-02-01" })),
                task("c", json!({ "profile_id": "w", "project_id": "2", "key": "SD-3", "title": "Old", "status": "done" })),
                task("d", json!({ "profile_id": "x", "project_id": "3", "key": "NO-1", "title": "Closed" })),
                task("e", json!({ "profile_id": "w", "key": "A-1", "title": "Assistant", "task_type": "assistant" })),
            ]
            .into(),
            ..Board::default()
        }
    }

    fn found(q: &str) -> Vec<String> {
        matches(refs(&board(), "h", "p"), q, 30).into_iter().map(|r| r.value).collect()
    }

    #[test]
    fn offers_what_the_profiles_agents_can_use() {
        assert_eq!(found(""), ["HE", "HE-12", "HE-1", "w:SD", "w:SD-3"]);
        assert_eq!(found("he-1"), ["HE-1", "HE-12"]);
        assert_eq!(found("dep"), ["HE-12", "w:SD", "w:SD-3"]);
        assert_eq!(found("untaw"), ["HE", "HE-12", "HE-1"], "somewhere in it");
        assert!(refs(&board(), "h", "nobody").is_empty());
    }

    #[test]
    fn an_at_sign_starts_a_reference_and_a_pick_ends_it() {
        let at = typed("see (@he-1 now", 9).unwrap();
        assert_eq!((at.start, at.end, at.query.as_str()), (5, 10, "he-"));
        assert_eq!(put("see (@he-1 now", &at, "HE-1"), ("see (HE-1 now".into(), 10));
        assert_eq!(put("@", &typed("@", 1).unwrap(), "HE"), ("HE ".into(), 3));
        assert!(typed("me@home", 7).is_none() && typed("@a b", 4).is_none() && typed("é", 1).is_none());
    }

    #[test]
    fn keys_that_name_something_are_mentions() {
        let said = |t: &str| mentions(t, refs(&board(), "h", "p")).into_iter().map(|r| r.value).collect::<Vec<_>>();
        assert_eq!(said("Do HE-1, then w:SD-3. And HE-1 again: HE."), ["HE-1", "w:SD-3", "HE"]);
        assert!(said("a/HE-1 #HE-1 HE-1/x HE-99 he-1").is_empty());
        assert!(may_mention("NASA") && !may_mention("nothing Here"));
    }
}

//! What the text of a reply leads to: tasks that it names by their keys, documents of the board, and the files that a
//! tool's answer says it kept (apps/web/src/components/task/thread/taskRefs.ts, docLinks.ts).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::api::Board;
use crate::logic::message::Attached;
use crate::model::Task;

/// A task's key in some text, with the profile it is qualified with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named<'a> {
    pub at: Range<usize>,
    /// Where the key alone starts.
    pub key_at: usize,
    pub profile: &'a str,
    pub key: &'a str,
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `HE-12` at the start of `s`: its length.
fn key_len(s: &str) -> Option<usize> {
    let first = s.chars().next().filter(char::is_ascii_uppercase)?;
    let letters = s.find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit())).unwrap_or(s.len());
    let rest = s.get(letters..)?.strip_prefix('-')?;
    let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    let after = &rest[digits..];
    let mut next = after.chars();
    let goes_on = match next.next() {
        Some('.') => next.next().is_some_and(word),
        Some(c) => word(c) || c == '-',
        None => false,
    };
    (first.is_ascii() && digits > 0 && !goes_on).then_some(letters + 1 + digits)
}

/// The keys in `text`, as `HE-12` or `work:HE-12`: not those in a path, an address or a longer word.
pub fn task_keys(text: &str) -> Vec<Named<'_>> {
    let mut out: Vec<Named<'_>> = Vec::new();
    let mut from = 0;
    for (dash, _) in text.match_indices('-') {
        if dash < from {
            continue;
        }
        let before = &text[from..dash];
        let start = dash - before.chars().rev().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit()).count();
        let Some(len) = key_len(&text[start..]) else { continue };
        let lead = &text[from..start];
        // `work:` before it, when that is a word of its own.
        let profile = lead.strip_suffix(':').map(|l| {
            let len = l.chars().rev().take_while(|c| word(*c) || matches!(c, '.' | '-')).count();
            let name = &l[l.len() - len..];
            name.trim_start_matches(['.', '-'])
        });
        let profile = profile.filter(|p| p.ends_with(word)).unwrap_or("");
        let at = if profile.is_empty() { start } else { start - 1 - profile.len() };
        let free = !text[..at].chars().next_back().is_some_and(|c| word(c) || matches!(c, '.' | '/' | ':' | '#' | '@' | '-'));
        if free {
            out.push(Named { at: at..start + len, key_at: start, profile, key: &text[start..start + len] });
            from = start + len;
        }
    }
    out
}

/// The tasks by every key they go or went by.
#[derive(Default)]
pub struct Keys(HashMap<String, Vec<Arc<Task>>>);

impl Keys {
    pub fn of(board: &Board) -> Self {
        let mut all: HashMap<String, Vec<Arc<Task>>> = HashMap::new();
        for t in board.tasks.values().filter(|t| t.kind != "review") {
            all.entry(t.key.to_uppercase()).or_default().push(t.clone());
            let project = t.project_id.as_ref().and_then(|id| board.projects.iter().find(|p| p.host_id == t.host_id && p.id == *id));
            let Some((_, number)) = t.key.rsplit_once('-') else { continue };
            for old in project.map_or(&[][..], |p| &p.former_keys) {
                all.entry(format!("{old}-{number}")).or_default().push(t.clone());
            }
        }
        Self(all)
    }

    /// The task that a key means, near the task `near` and with the profile `active` shown, and whether it is in the
    /// profile that was said.
    pub fn find(&self, board: &Board, key: &str, profile: &str, near: Option<&Task>, active: Option<&str>) -> Option<(&Arc<Task>, bool)> {
        let found = self.0.get(&key.to_uppercase()).filter(|f| !f.is_empty())?;
        let name = |t: &Task| board.profiles.iter().find(|p| p.host_id == t.host_id && p.id == t.profile_id).map(|p| p.name.as_str());
        let host = near.map(|n| n.host_id.as_str());
        if !profile.is_empty() {
            let inside = |t: &&Arc<Task>| name(t).is_some_and(|n| n.to_lowercase() == profile.to_lowercase()) || t.profile_id == profile;
            let mut own = found.iter().filter(inside);
            if let Some(t) = own.clone().find(|t| Some(t.host_id.as_str()) == host).or_else(|| own.next()) {
                return Some((t, true));
            }
        }
        let beside = near.and_then(|n| found.iter().find(|t| t.host_id == n.host_id && t.profile_id == n.profile_id));
        let shown = || active.and_then(|a| found.iter().find(|t| name(t) == Some(a)));
        beside.or_else(shown).or_else(|| found.first()).map(|t| (t, false))
    }

    /// Whether any task goes by `key`.
    pub fn has(&self, key: &str) -> bool {
        self.0.contains_key(&key.to_uppercase())
    }

    /// The keys, in an order of their own.
    pub fn keys(&self) -> impl Iterator<Item = (&String, usize)> {
        self.0.iter().map(|(k, t)| (k, t.len()))
    }
}

/// The path of the board's document that `url` leads to, on the board at `base` or one of this computer's.
pub fn document_path<'a>(url: &'a str, base: &str) -> Option<&'a str> {
    let path = if url.starts_with('/') {
        url
    } else {
        let (scheme, rest) = url.split_once("://")?;
        let at = rest.find('/')?;
        let host = rest[..at].rsplit_once(':').filter(|(_, port)| port.bytes().all(|b| b.is_ascii_digit())).map_or(&rest[..at], |(host, _)| host);
        let ours = url.strip_prefix(base.trim_end_matches('/')).is_some_and(|p| p.starts_with('/'));
        let here = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
        (matches!(scheme, "http" | "https") && (ours || here)).then(|| &rest[at..])?
    };
    let mut parts = path.strip_prefix("/docs/")?.split(['?', '#']).next()?.split('/').filter(|p| !p.is_empty());
    let (_, d, slug) = (parts.next()?, parts.next()?, parts.next());
    (d == "d" && slug.is_some()).then_some(path)
}

/// `attachments/<id>/<name>` in a tool's answer, for a name that ends in one of `kinds`.
fn kept(answer: &str, kinds: &[&str]) -> Option<Attached> {
    answer.match_indices("attachments").find_map(|(at, word)| {
        let slash = |c: char| matches!(c, '/' | '\\');
        let rest = answer[at + word.len()..].strip_prefix(slash)?.trim_start_matches(slash);
        let id = rest.get(..32).filter(|id| id.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let rest = rest[32..].strip_prefix(slash)?.trim_start_matches(slash);
        let name = &rest[..rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))).unwrap_or(rest.len())];
        // A sentence can end right after it.
        let end = kinds.iter().filter_map(|k| name.rfind(k).map(|at| at + k.len())).max()?;
        let name = &name[..end];
        let start = answer[..at].rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '`' | '(')).map_or(0, |i| i + 1);
        let whole = answer.len() - rest.len() + end;
        Some(Attached { id: id.to_owned(), name: name.to_owned(), path: answer[start..whole].to_owned() })
    })
}

/// The picture that `generate_image` or `edit_image` made.
pub fn kept_image(answer: &str) -> Option<Attached> {
    kept(answer, &[".png", ".jpg", ".webp", ".gif"])
}

/// The page that `html_render` drew.
pub fn kept_page(answer: &str) -> Option<Attached> {
    kept(answer, &[".html"])
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn keys_are_words_of_their_own() {
        let all = |text: &'static str| task_keys(text).into_iter().map(|n| (&text[n.at], n.profile, n.key)).collect::<Vec<_>>();
        assert_eq!(all("See HE-12, work:SD-3 (and A1-7)."), [("HE-12", "", "HE-12"), ("work:SD-3", "work", "SD-3"), ("A1-7", "", "A1-7")]);
        assert_eq!(all("HE-1 HE-2."), [("HE-1", "", "HE-1"), ("HE-2", "", "HE-2")]);
        for text in ["ia/HE-12", "x.HE-12", "#HE-12", "HE-12-fix", "HE-12a", "HE-12.rs", "he-12", "UTF-", "https://a.b/HE-9", "a-HE-9", "@HE-9", ":HE-9"] {
            assert!(all(text).is_empty(), "{text}");
        }
        assert_eq!(all("é HE-12 é")[0].0, "HE-12");
    }

    #[test]
    fn a_key_means_the_task_nearest_to_where_it_is_said() {
        let task = |host: &str, profile: &str, id: &str, key: &str, project: &str| -> ((String, String), Arc<Task>) {
            (
                (host.into(), id.into()),
                Arc::new(
                    serde_json::from_value(json!({ "host_id": host, "profile_id": profile, "id": id, "key": key, "kind": "task", "project_id": project }))
                        .unwrap(),
                ),
            )
        };
        let board = Board {
            tasks: [task("h", "p", "1", "HE-1", "x"), task("h", "q", "2", "HE-1", "y"), task("i", "p", "3", "NEW-4", "z")].into(),
            profiles: serde_json::from_value(json!([{ "host_id": "h", "id": "p", "name": "Work" }, { "host_id": "h", "id": "q", "name": "Home" }, { "host_id": "i", "id": "p", "name": "Work" }])).unwrap(),
            projects: serde_json::from_value(json!([{ "host_id": "i", "id": "z", "key": "NEW", "former_keys": ["OLD"] }])).unwrap(),
            ..Board::default()
        };
        let keys = Keys::of(&board);
        let find = |key: &str, profile: &str, near: Option<&str>, active: Option<&str>| {
            keys.find(&board, key, profile, near.map(|id| &*board.tasks[&("h".to_owned(), id.to_owned())]), active).map(|(t, q)| (t.id.clone(), q))
        };
        assert_eq!(find("HE-1", "", Some("2"), Some("Work")), Some(("2".into(), false)));
        assert_eq!(find("HE-1", "", None, Some("Home")), Some(("2".into(), false)));
        assert_eq!(find("HE-1", "work", Some("2"), None), Some(("1".into(), true)));
        assert_eq!(find("OLD-4", "nobody", None, None), Some(("3".into(), false)));
        assert_eq!(find("HE-9", "", None, None), None);
        assert!(keys.has("he-1") && !keys.has("HE-9"));
    }

    #[test]
    fn a_document_is_the_boards_own() {
        let of = |url| document_path(url, "https://board.example:7879/");
        assert_eq!(of("https://board.example:7879/docs/personal/d/plan/-/v/2?x#y"), Some("/docs/personal/d/plan/-/v/2?x#y"));
        assert_eq!(of("http://localhost:7879/docs/personal/d/plan"), Some("/docs/personal/d/plan"));
        assert_eq!(of("/docs/personal/d/plan"), Some("/docs/personal/d/plan"));
        for url in
            ["https://docs.example/docs/a/d/b", "/docs/personal", "/docs/a/x/b", "/t/1", "mailto:a@b.c", "https://board.example:7879.evil.example/docs/a/d/b"]
        {
            assert_eq!(of(url), None, "{url}");
        }
    }

    #[test]
    fn a_kept_file_is_found_in_what_a_tool_answered() {
        let id = "0123456789abcdef0123456789ABCDEF";
        let at = |path: &str| Some(Attached { id: id.into(), name: "a-page.html".into(), path: path.into() });
        assert_eq!(kept_page(&format!("Kept at /data/attachments/{id}/a-page.html. The user sees it.")), at(&format!("/data/attachments/{id}/a-page.html")));
        assert_eq!(kept_image(&format!("attachments/{id}/cat.png")).map(|f| f.name), Some("cat.png".into()));
        assert_eq!(kept_image(&format!("attachments/{id}/a-page.html")), None);
        assert_eq!(kept_page("attachments/short/a.html"), None);
    }
}

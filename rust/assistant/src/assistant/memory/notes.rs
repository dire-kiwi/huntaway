//! The assistant's notes by topic (HE-36; apps/server/src/assistant/memory/notes.ts): files in its workspace's
//! `memory/` folder (not the daily logs) whose frontmatter gives keywords, as a skill's gives its name and description.
//! A run's instructions list them by name and description only; a note's body is put before a message that names one
//! of its keywords, and the assistant reads it at its path when its topic comes up otherwise.
//!
//! `keywords` may be a list (`[a, b]` or `- a` lines) or words split by commas; `triggers` is taken as another name for
//! it. The type is `metadata.type` (or `type`): `user`, `feedback`, `project` or `reference`. A file without keywords
//! is as it was before notes: not loaded, nor listed.

use std::collections::HashMap;

use huntaway_prompts::texts::memory::{LOG_DIR, NOTE_TYPES, Note};
use unicode_normalization::UnicodeNormalization;

/// The most notes a run looks at, and how long a description it lists.
pub const MAX_NOTES: usize = 100;
pub const MAX_NOTE_DESCRIPTION: usize = 300;
/// The most keywords a note has, and the most notes put before one message.
pub const MAX_KEYWORDS: usize = 30;
pub const MAX_NOTES_LOADED: usize = 5;

/// Whether `name` is a daily log's: `YYYY-MM-DD.md`.
fn log_name(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 13
        && name.ends_with(".md")
        && b[..10].iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// Whether `rel` is a daily log: `memory/YYYY-MM-DD.md`.
pub fn is_log(rel: &str) -> bool {
    rel.strip_prefix(LOG_DIR)
        .and_then(|r| r.strip_prefix('/'))
        .is_some_and(log_name)
}

/// Whether the file `name` in `memory/` may be a note: a Markdown file that isn't a daily log.
pub fn may_be_note(name: &str) -> bool {
    name.ends_with(".md") && !name.starts_with('.') && !log_name(name)
}

// ---- frontmatter ----

/// A frontmatter value: a scalar, or a list. Nested keys are dotted (`metadata.type`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    List(Vec<String>),
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// `s` without a comment after it (` # …`).
fn uncommented(s: &str) -> String {
    let mut cut = None;
    let mut prev_space = true;
    for (i, c) in s.char_indices() {
        if c == '#' && prev_space {
            // The match starts at the whitespace before it, or at the start.
            cut = Some(if i == 0 {
                0
            } else {
                s[..i].char_indices().last().map_or(0, |(j, _)| j)
            });
            break;
        }
        prev_space = c.is_whitespace();
    }
    match cut {
        Some(i) => s[..i].trim().to_owned(),
        None => s.trim().to_owned(),
    }
}

/// A scalar, quoted or not.
fn scalar(raw: &str) -> String {
    let s = raw.trim();
    for q in ['"', '\''] {
        if s.starts_with(q)
            && let Some(end) = s[1..].find(q)
        {
            return s[1..1 + end].to_owned();
        }
    }
    uncommented(s)
}

/// The items of a flow list's inside (`a, "b, c", 'd'`), split on commas outside quotes.
fn flow_items(inside: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in inside.chars() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                cur.push(c);
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            None if c == ',' => out.push(std::mem::take(&mut cur)),
            None => cur.push(c),
        }
    }
    out.push(cur);
    out.iter()
        .map(|s| scalar(s))
        .filter(|s| !s.is_empty())
        .collect()
}

/// A value on its key's line: a flow list (`[a, b]`) or a scalar.
fn inline(raw: &str) -> Value {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix('[') {
        let inside = match s.rfind(']') {
            Some(end) if end > 0 => &s[1..end],
            _ => rest,
        };
        return Value::List(flow_items(inside));
    }
    Value::Text(scalar(s))
}

/// A line's `key: value`, if it is one (`^([A-Za-z0-9_-]+)\s*:(?:\s+(.*))?$`).
fn key_of(line: &str) -> Option<(&str, &str)> {
    let end = line
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(line.len());
    if end == 0 {
        return None;
    }
    let name = &line[..end];
    let rest = line[end..].trim_start();
    let rest = rest.strip_prefix(':')?;
    if rest.is_empty() {
        return Some((name, ""));
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some((name, rest.trim_start()))
}

/// A Markdown file's frontmatter and the rest of it: the frontmatter's keys (nested ones dotted, one level deep) with
/// their values, or None when it has none (and the body is the whole file).
pub fn split_frontmatter(text: &str) -> (Option<HashMap<String, Value>>, String) {
    let content = text.strip_prefix('\u{feff}').unwrap_or(text);
    let all: Vec<&str> = content
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    if all.first().map(|l| l.trim_end()) != Some("---") {
        return (None, text.to_owned());
    }
    let Some(end) = all
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, l)| l.trim_end() == "---" || l.trim_end() == "...")
        .map(|(i, _)| i)
    else {
        return (None, text.to_owned());
    };
    let ls = &all[1..end];
    let mut fields = HashMap::new();
    let mut parent: Option<String> = None;
    let mut parent_indent = 0;
    let mut i = 0;
    while i < ls.len() {
        let line = ls[i];
        if line.trim().is_empty() || line.trim().starts_with('#') {
            i += 1;
            continue;
        }
        let ind = indent_of(line);
        if parent.is_some() && ind <= parent_indent {
            parent = None;
        }
        // Only a top-level key, or one nested in a top-level key.
        if ind > 0 && parent.is_none() {
            i += 1;
            continue;
        }
        let Some((name, raw)) = key_of(line.trim()) else {
            i += 1;
            continue;
        };
        let key = match &parent {
            None => name.to_owned(),
            Some(p) => format!("{p}.{name}"),
        };
        let value = if uncommented(raw).is_empty() {
            String::new()
        } else {
            raw.trim().to_owned()
        };
        if value.starts_with('>') || value.starts_with('|') {
            let mut block = vec![];
            while i + 1 < ls.len() && (ls[i + 1].trim().is_empty() || indent_of(ls[i + 1]) > ind) {
                i += 1;
                block.push(ls[i].trim());
            }
            let sep = if value.starts_with('>') { " " } else { "\n" };
            fields.insert(key, Value::Text(block.join(sep).trim().to_owned()));
            i += 1;
            continue;
        }
        if !value.is_empty() {
            fields.insert(key, inline(&value));
            i += 1;
            continue;
        }
        // Nothing on its line: a list of `- ` items below it, or (at the top) keys nested in it.
        let mut items = vec![];
        let mut j = i + 1;
        while j < ls.len() {
            let l = ls[j];
            if l.trim().is_empty() {
                j += 1;
                continue;
            }
            let t = l.trim();
            if indent_of(l) < ind || !(t == "-" || t.starts_with("- ")) {
                break;
            }
            let item = scalar(&t[1..]);
            if !item.is_empty() {
                items.push(item);
            }
            j += 1;
        }
        if !items.is_empty() {
            fields.insert(key, Value::List(items));
            i = j;
            continue;
        } else if parent.is_none() {
            parent = Some(name.to_owned());
            parent_indent = ind;
        }
        i += 1;
    }
    (Some(fields), all[end + 1..].join("\n"))
}

fn as_text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Text(s) => Some(s.clone()),
        Value::List(l) => Some(l.join(", ")),
    }
}

/// A list given as a list or as words split by commas.
fn as_list(v: Option<&Value>) -> Vec<String> {
    match v {
        None => vec![],
        Some(Value::Text(s)) => flow_items(s),
        Some(Value::List(l)) => l
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `body` without the blank lines it starts with (`/^\s*\n/`).
fn without_leading_blank(body: &str) -> &str {
    let ws = body.len() - body.trim_start().len();
    match body[..ws].rfind('\n') {
        Some(i) => &body[i + 1..],
        None => body,
    }
}

/// The note in file `rel` (with text `text`) and its body, or None when it gives no keywords (it isn't a note).
pub fn parse_note(rel: &str, text: &str) -> Option<(Note, String)> {
    let (fields, body) = split_frontmatter(text);
    let fields = fields?;
    let mut keywords: Vec<String> = vec![];
    for k in as_list(fields.get("keywords"))
        .into_iter()
        .chain(as_list(fields.get("triggers")))
        .chain(as_list(fields.get("metadata.keywords")))
    {
        let k = collapse(&k);
        if k.strip_suffix('*').unwrap_or(&k).trim().is_empty() || keywords.contains(&k) {
            continue;
        }
        keywords.push(k);
    }
    keywords.truncate(MAX_KEYWORDS);
    if keywords.is_empty() {
        return None;
    }
    let kind = as_text(fields.get("metadata.type"))
        .or_else(|| as_text(fields.get("type")))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let base = rel.rsplit('/').next().unwrap_or(rel);
    let base = base.strip_suffix(".md").unwrap_or(base);
    let description = collapse(&as_text(fields.get("description")).unwrap_or_default());
    let description = if description.chars().count() > MAX_NOTE_DESCRIPTION {
        format!(
            "{}…",
            description
                .chars()
                .take(MAX_NOTE_DESCRIPTION - 1)
                .collect::<String>()
        )
    } else {
        description
    };
    let name = as_text(fields.get("name"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some((
        Note {
            rel: rel.to_owned(),
            name: if name.is_empty() {
                base.to_owned()
            } else {
                name
            },
            description,
            kind: NOTE_TYPES.contains(&kind.as_str()).then_some(kind),
            keywords,
        },
        without_leading_blank(&body).to_owned(),
    ))
}

// ---- keywords ----

fn fold(s: &str) -> String {
    s.nfkc().collect::<String>().to_lowercase()
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `text` names `keyword`: as whole words, in any case, with any spaces between its words. A keyword ending in
/// `*` is the start of a word (`invoic*` names "invoices").
pub fn names_keyword(text: &str, keyword: &str) -> bool {
    let k = fold(keyword);
    let k = k.trim();
    let prefix = k.ends_with('*');
    let words: Vec<&str> = k
        .strip_suffix('*')
        .unwrap_or(k)
        .split_whitespace()
        .collect();
    if words.is_empty() {
        return false;
    }
    let pattern = words
        .iter()
        .map(|w| regex::escape(w))
        .collect::<Vec<_>>()
        .join(r"\s+");
    let Ok(re) = regex::Regex::new(&pattern) else {
        return false;
    };
    let t = fold(text);
    let mut at = 0;
    while at <= t.len() {
        let Some(m) = re.find_at(&t, at) else {
            return false;
        };
        let before = t[..m.start()].chars().next_back();
        let after = t[m.end()..].chars().next();
        if !before.is_some_and(word_char) && (prefix || !after.is_some_and(word_char)) {
            return true;
        }
        // Try again from the next character after where this one started.
        at = m.start() + t[m.start()..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// The notes `text` names a keyword of.
pub fn notes_named<'a>(notes: &'a [Note], text: &str) -> Vec<&'a Note> {
    if text.trim().is_empty() {
        return vec![];
    }
    notes
        .iter()
        .filter(|n| n.keywords.iter().any(|k| names_keyword(text, k)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INVOICES: &str = "---\nname: Invoices\ndescription: How the user bills their clients # and who\nkeywords: [invoice, billing, 'Xero', \"tax return\"]\nmetadata:\n  type: project\n---\n\n# Invoices\n- Sent on the 1st, through Xero.\n";

    fn note(rel: &str, keywords: &[&str]) -> Note {
        Note {
            rel: rel.into(),
            name: rel.into(),
            description: String::new(),
            kind: None,
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
        }
    }

    #[test]
    fn a_notes_frontmatter_is_read() {
        let (n, body) = parse_note("memory/invoices.md", INVOICES).expect("a note");
        assert_eq!(n.rel, "memory/invoices.md");
        assert_eq!(n.name, "Invoices");
        assert_eq!(n.description, "How the user bills their clients");
        assert_eq!(n.kind.as_deref(), Some("project"));
        assert_eq!(n.keywords, ["invoice", "billing", "Xero", "tax return"]);
        assert_eq!(body, "# Invoices\n- Sent on the 1st, through Xero.\n");
    }

    #[test]
    fn keywords_may_be_lines_commas_or_triggers() {
        let (n, _) = parse_note(
            "memory/car.md",
            "---\r\ntype: reference\r\nkeywords:\r\n  - car\r\n  - \"Mog's vet\"\r\n---\r\nbody",
        )
        .unwrap();
        assert_eq!(n.keywords, ["car", "Mog's vet"]);
        assert_eq!(n.kind.as_deref(), Some("reference"));
        assert_eq!(n.name, "car");
        let (c, _) = parse_note(
            "memory/a.md",
            "---\ndescription: >\n  Two\n  lines\nkeywords: one, two words\ntriggers: [three, one]\n---\n",
        )
        .unwrap();
        assert_eq!(c.keywords, ["one", "two words", "three"]);
        assert_eq!(c.description, "Two lines");
        let (nested, _) =
            split_frontmatter("---\nmetadata:\n  type: user\n  keywords:\n  - a\nname: x\n---\n");
        let nested = nested.unwrap();
        assert_eq!(
            nested.get("metadata.keywords"),
            Some(&Value::List(vec!["a".into()]))
        );
        assert_eq!(
            nested.get("metadata.type"),
            Some(&Value::Text("user".into()))
        );
        assert_eq!(nested.get("name"), Some(&Value::Text("x".into())));
    }

    #[test]
    fn a_type_that_isnt_one_of_the_four_is_none() {
        for t in ["user", "feedback", "project", "reference"] {
            let (n, _) = parse_note(
                "memory/a.md",
                &format!("---\nkeywords: a\ntype: {t}\n---\n"),
            )
            .unwrap();
            assert_eq!(n.kind.as_deref(), Some(t));
        }
        let (n, _) = parse_note(
            "memory/a.md",
            "---\nkeywords: a\nmetadata:\n  type: secret\n---\n",
        )
        .unwrap();
        assert_eq!(n.kind, None);
    }

    #[test]
    fn a_file_without_keywords_isnt_a_note() {
        assert!(parse_note("memory/a.md", "# Just notes\n- keywords: a\n").is_none());
        assert!(
            parse_note(
                "memory/a.md",
                "---\nname: A\ndescription: no keywords\n---\nbody"
            )
            .is_none()
        );
        assert!(parse_note("memory/a.md", "---\nkeywords: []\n---\n").is_none());
        assert!(parse_note("memory/a.md", "---\nkeywords: [a]\nno end").is_none());
        assert!(
            split_frontmatter("text\n---\nkeywords: a\n---\n")
                .0
                .is_none()
        );
    }

    #[test]
    fn daily_logs_arent_notes() {
        assert!(is_log("memory/2026-11-16.md"));
        assert!(
            !(is_log("memory/invoices.md")
                || is_log("memory/a/2026-11-16.md")
                || is_log("2026-11-16.md"))
        );
        assert!(may_be_note("invoices.md"));
        assert!(
            !(may_be_note("2026-11-16.md")
                || may_be_note("notes.txt")
                || may_be_note(".hidden.md"))
        );
    }

    #[test]
    fn a_keyword_is_matched_as_whole_words() {
        assert!(names_keyword("Did the INVOICE go out?", "invoice"));
        assert!(names_keyword("about my tax\n  return", "Tax Return"));
        assert!(names_keyword("(Xero)", "xero"));
        assert!(names_keyword("Ein Überweisung", "überweisung"));
        assert!(!names_keyword("the invoices", "invoice"));
        assert!(!names_keyword("reinvoice", "invoice"));
        assert!(!names_keyword("tax season, return it", "tax return"));
        assert!(names_keyword("three invoices", "invoic*"));
        assert!(!names_keyword("reinvoiced", "invoic*"));
        assert!(names_keyword("I use C++ daily", "c++"));
        assert!(!names_keyword("anything", "a.y"));
        assert!(!names_keyword("anything", "*"));
    }

    #[test]
    fn only_the_notes_a_message_names_match() {
        let notes = [
            note("memory/invoices.md", &["invoice", "billing"]),
            note("memory/car.md", &["car"]),
        ];
        let named: Vec<_> = notes_named(&notes, "Is billing done?")
            .iter()
            .map(|n| n.rel.clone())
            .collect();
        assert_eq!(named, ["memory/invoices.md"]);
        assert!(notes_named(&notes, "Book a table for two").is_empty());
        assert!(notes_named(&notes, "").is_empty());
    }
}

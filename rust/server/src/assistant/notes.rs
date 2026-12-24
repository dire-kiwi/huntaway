//! Notes by topic: files in `memory/` whose frontmatter names keywords, put before a message that says one.

use std::collections::HashMap;

use icu_normalizer::ComposingNormalizerBorrowed;

use crate::platform::text::{clip, some};
use crate::prompts::memory::{LOG_DIR, NOTE_TYPES, Note};

pub const MAX_NOTES: usize = 100;
const MAX_DESCRIPTION: usize = 300;
const MAX_KEYWORDS: usize = 30;
pub const MAX_LOADED: usize = 5;

/// Whether a file is named by a day.
fn is_day(name: &str) -> bool {
    let Some(day) = name.strip_suffix(".md") else { return false };
    day.len() == 10 && day.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}
pub fn is_log(rel: &str) -> bool {
    rel.strip_prefix(LOG_DIR).and_then(|r| r.strip_prefix('/')).is_some_and(is_day)
}
pub fn may_be_note(name: &str) -> bool {
    name.ends_with(".md") && !name.starts_with('.') && !is_day(name)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    Text(String),
    List(Vec<String>),
}
impl Field {
    fn text(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::List(l) => l.join(", "),
        }
    }
    fn list(&self) -> Vec<String> {
        match self {
            Self::Text(s) => flow_items(s),
            Self::List(l) => l.iter().filter_map(|s| some(s)).collect(),
        }
    }
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start().len()
}
fn uncommented(s: &str) -> &str {
    let is_comment = |i: usize| s[..i].chars().next_back().is_none_or(char::is_whitespace);
    s.match_indices('#').find(|(i, _)| is_comment(*i)).map_or(s, |(i, _)| &s[..i]).trim()
}
fn scalar(raw: &str) -> String {
    let s = raw.trim();
    for q in ['"', '\''] {
        if let Some((inside, _)) = s.strip_prefix(q).and_then(|rest| rest.split_once(q)) {
            return inside.into();
        }
    }
    uncommented(s).into()
}
fn flow_items(inside: &str) -> Vec<String> {
    let mut quote = None;
    let is_comma = |c: char| {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None => return c == ',',
            Some(_) => {}
        }
        false
    };
    inside.split(is_comma).map(scalar).filter(|s| !s.is_empty()).collect()
}
fn inline(raw: &str) -> Field {
    let s = raw.trim();
    let Some(rest) = s.strip_prefix('[') else { return Field::Text(scalar(s)) };
    Field::List(flow_items(rest.rfind(']').map_or(rest, |end| &rest[..end])))
}
/// `key: value`, with a blank (or nothing) after the colon.
fn key_value(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(':')?;
    let key = key.trim_end();
    let is_key = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (is_key && (value.is_empty() || value.starts_with(char::is_whitespace))).then(|| (key, value.trim()))
}

/// A text's frontmatter, as far as notes use YAML, and what comes after it.
pub fn split_frontmatter(text: &str) -> (Option<HashMap<String, Field>>, String) {
    let all: Vec<&str> = text.strip_prefix('\u{feff}').unwrap_or(text).split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let end = all.iter().skip(1).position(|l| matches!(l.trim_end(), "---" | "...")).map(|i| i + 1);
    let Some(end) = end.filter(|_| all[0].trim_end() == "---") else { return (None, text.into()) };
    let lines = &all[1..end];
    let mut fields = HashMap::new();
    let mut parent: Option<(&str, usize)> = None;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.trim().is_empty() || line.trim().starts_with('#') {
            continue;
        }
        let at = indent(line);
        parent = parent.filter(|(_, p)| at > *p);
        if at > 0 && parent.is_none() {
            continue;
        }
        let Some((name, value)) = key_value(line.trim()) else { continue };
        let key = parent.map_or_else(|| name.to_owned(), |(p, _)| format!("{p}.{name}"));
        let value = if uncommented(value).is_empty() { "" } else { value };
        if value.starts_with(['>', '|']) {
            let mut block = vec![];
            while let Some(next) = lines.get(i).filter(|l| l.trim().is_empty() || indent(l) > at) {
                block.push(next.trim());
                i += 1;
            }
            fields.insert(key, Field::Text(block.join(if value.starts_with('>') { " " } else { "\n" }).trim().into()));
        } else if !value.is_empty() {
            fields.insert(key, inline(value));
        } else {
            let (mut items, mut j) = (vec![], i);
            while let Some(l) = lines.get(j) {
                let t = l.trim();
                if !t.is_empty() {
                    if indent(l) < at || !(t == "-" || t.starts_with("- ")) {
                        break;
                    }
                    items.extend(some(&scalar(&t[1..])));
                }
                j += 1;
            }
            if !items.is_empty() {
                fields.insert(key, Field::List(items));
                i = j;
            } else if parent.is_none() {
                parent = Some((name, at));
            }
        }
    }
    (Some(fields), all[end + 1..].join("\n"))
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
/// The text without the blank lines it starts with.
fn without_blank_start(s: &str) -> &str {
    let start = s.len() - s.trim_start().len();
    s[..start].rfind('\n').map_or(s, |i| &s[i + 1..])
}

pub fn parse(rel: &str, text: &str) -> Option<(Note, String)> {
    let (fields, body) = split_frontmatter(text);
    let fields = fields?;
    let field = |name: &str| fields.get(name).map(Field::text).unwrap_or_default();
    let mut keywords: Vec<String> = vec![];
    for k in ["keywords", "triggers", "metadata.keywords"].iter().filter_map(|n| fields.get(*n)).flat_map(Field::list) {
        let k = one_line(&k);
        if !k.strip_suffix('*').unwrap_or(&k).trim().is_empty() && !keywords.contains(&k) {
            keywords.push(k);
        }
    }
    keywords.truncate(MAX_KEYWORDS);
    if keywords.is_empty() {
        return None;
    }
    let kind = field(if fields.contains_key("metadata.type") { "metadata.type" } else { "type" }).trim().to_owned();
    let base = rel.rsplit('/').next().unwrap_or(rel).trim_end_matches(".md");
    let note = Note {
        rel: rel.into(),
        name: some(&field("name")).unwrap_or_else(|| base.into()),
        description: clip(&one_line(&field("description")), MAX_DESCRIPTION),
        kind: NOTE_TYPES.contains(&&*kind).then_some(kind),
        keywords,
    };
    Some((note, without_blank_start(&body).into()))
}

fn fold(s: &str) -> String {
    ComposingNormalizerBorrowed::new_nfkc().normalize(s).to_lowercase()
}
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
/// The rest of a text after a keyword's words, apart by any blanks.
fn after_words<'a>(text: &'a str, words: &[&str]) -> Option<&'a str> {
    let (first, others) = words.split_first()?;
    let mut rest = text.strip_prefix(first)?;
    for w in others {
        let next = rest.trim_start();
        if next.len() == rest.len() {
            return None;
        }
        rest = next.strip_prefix(w)?;
    }
    Some(rest)
}
/// Whether a text has a keyword as whole words, or as the start of one when it ends with `*`.
fn has_keyword(text: &str, keyword: &str) -> bool {
    let k = fold(keyword);
    let k = k.trim();
    let starts = k.strip_suffix('*');
    let words: Vec<&str> = starts.unwrap_or(k).split_whitespace().collect();
    let Some(first) = words.first() else { return false };
    text.match_indices(first).any(|(i, _)| {
        let is_start = !text[..i].chars().next_back().is_some_and(is_word);
        is_start && after_words(&text[i..], &words).is_some_and(|rest| starts.is_some() || !rest.starts_with(is_word))
    })
}
pub fn names(note: &Note, message: &str) -> bool {
    let text = fold(message);
    note.keywords.iter().any(|k| has_keyword(&text, k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::text::memory_file;
    use crate::prompts::memory::{NoteLoaded, notes_before, notes_index};

    const INVOICES: &str = "---\nname: Invoices\ndescription: How the user bills their clients # and who\nkeywords: [invoice, billing, 'Xero', \"tax return\"]\nmetadata:\n  type: project\n---\n\n# Invoices\n- Sent on the 1st, through Xero.\n";

    fn note(rel: &str, text: &str) -> Note {
        parse(rel, text).expect("a note").0
    }

    #[test]
    fn frontmatter_is_read() {
        let (n, body) = parse("memory/invoices.md", INVOICES).unwrap();
        assert_eq!((&*n.name, &*n.description, n.kind.as_deref()), ("Invoices", "How the user bills their clients", Some("project")));
        assert_eq!(n.keywords, ["invoice", "billing", "Xero", "tax return"]);
        assert_eq!(body, "# Invoices\n- Sent on the 1st, through Xero.\n");

        let lines = note("memory/car.md", "---\r\ntype: reference\r\nkeywords:\r\n  - car\r\n  - \"Mog's vet\"\r\n---\r\nbody");
        assert_eq!((lines.keywords, lines.kind.as_deref(), &*lines.name), (vec!["car".into(), "Mog's vet".into()], Some("reference"), "car"));
        let commas = note("memory/a.md", "---\ndescription: >\n  Two\n  lines\nkeywords: one, two words\ntriggers: [three, one]\n---\n");
        assert_eq!((commas.keywords, &*commas.description), (vec!["one".into(), "two words".into(), "three".into()], "Two lines"));
        let nested = split_frontmatter("---\nmetadata:\n  type: user\n  keywords:\n  - a\nname: x\n---\n").0.unwrap();
        assert_eq!(nested["metadata.keywords"], Field::List(vec!["a".into()]));
        assert_eq!([&nested["metadata.type"], &nested["name"]], [&Field::Text("user".into()), &Field::Text("x".into())]);
        assert_eq!(note("memory/a.md", "---\nkeywords: a\nmetadata:\n  type: secret\n---\n").kind, None);
    }

    #[test]
    fn a_file_without_keywords_or_named_by_a_day_isnt_a_note() {
        for text in ["# Just notes\n- keywords: a\n", "---\nname: A\n---\nbody", "---\nkeywords: []\n---\n", "---\nkeywords: [a]\nno end"] {
            assert!(parse("memory/a.md", text).is_none(), "{text}");
        }
        assert!(is_log("memory/2026-11-16.md") && may_be_note("invoices.md"));
        assert!(!is_log("memory/invoices.md") && !is_log("memory/a/2026-11-16.md") && !is_log("2026-11-16.md"));
        assert!(!may_be_note("2026-11-16.md") && !may_be_note("notes.txt") && !may_be_note(".hidden.md"));
    }

    #[test]
    fn a_keyword_is_found_as_whole_words_in_any_case() {
        let has = |text: &str, k: &str| has_keyword(&fold(text), k);
        for (text, k) in [
            ("Did the INVOICE go out?", "invoice"),
            ("about my tax\n  return", "Tax Return"),
            ("(Xero)", "xero"),
            ("Ein Überweisung", "überweisung"),
            ("three invoices", "invoic*"),
            ("I use C++ daily", "c++"),
            ("a ﬁle", "file"),
        ] {
            assert!(has(text, k), "{k}");
        }
        for (text, k) in [
            ("the invoices", "invoice"),
            ("reinvoice", "invoice"),
            ("tax season, return it", "tax return"),
            ("reinvoiced", "invoic*"),
            ("anything", "a.y"),
            ("anything", "*"),
        ] {
            assert!(!has(text, k), "{k}");
        }
        let n = note("memory/invoices.md", INVOICES);
        assert!(names(&n, "Is billing done?") && !names(&n, "Book a table for two") && !names(&n, ""));
    }

    #[test]
    fn a_run_gets_the_index_and_a_message_its_notes() {
        let (n, body) = parse("memory/invoices.md", INVOICES).unwrap();
        let index = notes_index(std::slice::from_ref(&n));
        assert!(index.contains("\n- `memory/invoices.md` (project): Invoices — How the user bills their clients") && !index.contains("Sent on"));
        let load = |text: &str| NoteLoaded { note: n.clone(), file: memory_file(Some(text), false, 8000, 16384) };
        let car = note("memory/car.md", "---\nkeywords: car\n---\n");
        let said = notes_before(&[load(&body)], &[car]);
        assert!(said.starts_with("<memory-notes>\n") && said.ends_with("</memory-notes>\n\n"));
        assert!(said.contains("<memory-file path=\"memory/invoices.md\">\n# Invoices\n- Sent on the 1st, through Xero.\n</memory-file>"));
        assert!(said.contains("aren't loaded here too: `memory/car.md`"));
        assert!(notes_before(&[load(&"x".repeat(9000))], &[]).contains("is 9,000 characters, over the 8,000 that are loaded"));
    }
}

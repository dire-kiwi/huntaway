//! The text side of task titles (agents/titles/text.ts; huntaway's agent/title.ts): what of the model's reply is a
//! title, which user messages are worth asking about, and which refresh is the latest. Plain functions;
//! [`super::Titles`] calls the model and saves. What the model is sent is huntaway-prompts'
//! (`texts::side_calls::refresh_input`, `texts::misc::title_input`).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

pub use huntaway_prompts::texts::side_calls::{
    AGENT_CHARS, DESCRIPTION_CHARS, MESSAGE_CHARS, MESSAGES, RefreshTask, Steering, refresh_input,
};

use crate::json::js_trim;

/// Longest reply to the refresh prompt taken as a title, in words (it's asked for 8 at most).
pub const MAX_WORDS: usize = 10;

/// The heading of a message that lists attached files (huntaway's attachments.ts `HEADER`).
const ATTACHED: &str = "Attached files:";

/// Whitespace as JavaScript's `\s` (with the `u` flag) takes it.
pub fn js_space(c: char) -> bool {
    c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}')
}

/// `s.split(/\s+/u)` without the empty words.
pub fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(js_space).filter(|w| !w.is_empty())
}

static QUOTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"^["'`*“”]+|["'`*“”]+$"#).expect("a regex"));
static PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!:;]+$").expect("a regex"));
static NOT_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").expect("a regex"));
static WORD_CHAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]").expect("a regex"));

/// The model's reply as a title: its first non-empty line, without a heading's `#`, a `Title:` label, quotes, emphasis
/// or trailing punctuation, at most 120 characters.
pub fn clean(s: &str) -> String {
    let line = s.lines().map(js_trim).find(|l| !l.is_empty()).unwrap_or("");
    let mut line = js_trim(line.trim_start_matches('#')).to_owned();
    if let Some(rest) = line.strip_prefix("Title:") {
        line = rest.to_owned();
    }
    let line = js_trim(&line).to_owned();
    let line = QUOTES.replace_all(&line, "").into_owned();
    let line = js_trim(&PUNCTUATION.replace(&line, "")).to_owned();
    line.chars().take(120).collect()
}

/// `s` lowercased, with its quotes and punctuation as spaces and its spaces collapsed, to compare titles by.
fn words_of(s: &str) -> String {
    js_trim(&NOT_WORD.replace_all(&s.to_lowercase(), " ")).to_owned()
}

/// Words a sentence saying the title still fits is made of, in `words_of`'s form.
const KEEP_FILLER: &[&str] = &[
    "keep",
    "keeping",
    "kept",
    "the",
    "task",
    "s",
    "title",
    "current",
    "existing",
    "same",
    "original",
    "present",
    "its",
    "it",
    "this",
    "as",
    "is",
    "unchanged",
    "no",
    "change",
    "changes",
    "changed",
    "needed",
    "still",
    "fits",
    "fine",
    "applies",
    "accurate",
    "stays",
    "remains",
    "nothing",
    "needs",
    "ok",
    "good",
];
/// Those of them that say it: one of these makes a sentence of filler a KEEP.
const KEEP_SAYS: &[&str] = &[
    "keep",
    "keeping",
    "kept",
    "unchanged",
    "change",
    "changes",
    "changed",
    "fits",
    "fine",
    "applies",
    "accurate",
    "stays",
    "remains",
];

/// A reply (cleaned, see [`clean`]) that the title (`current`) still fits: KEEP, or KEEP with an explanation after it,
/// or a sentence that says so instead ("Keep the task title “Say hello”", "No changes needed"): one that, besides the
/// current title (once), is only words like these, with one that says to keep it. A title that only starts with
/// "Keep" ("Keep the title bar visible") is a title.
pub fn is_keep(reply: &str, current: &str) -> bool {
    if let Some(rest) = js_trim(reply).strip_prefix("KEEP")
        && !WORD_CHAR.is_match(rest)
    {
        return true;
    }
    let mut r = format!(" {} ", words_of(reply));
    let t = words_of(current);
    if !t.is_empty() {
        r = r.replacen(&format!(" {t} "), " ", 1);
    }
    let words: Vec<&str> = r.split(' ').filter(|w| !w.is_empty()).collect();
    !words.is_empty()
        && words.iter().all(|w| KEEP_FILLER.contains(w))
        && words.iter().any(|w| KEEP_SAYS.contains(w))
}

/// The title in a reply to the refresh prompt for a task titled `current`, if it gives one: not KEEP (or a sentence
/// saying to keep it), and not so long that it's more of a summary than a title.
pub fn new_title(reply: &str, current: &str) -> Option<String> {
    let n = words(reply).count();
    (!is_keep(reply, current) && (1..=MAX_WORDS).contains(&n)).then(|| reply.to_owned())
}

/// Whether a message the user sent may say something about what the task is about: it has words besides links and
/// attached files.
pub fn worth_asking(text: &str) -> bool {
    let mut attached = false;
    text.lines().map(js_trim).any(|line| {
        attached = line == ATTACHED || (attached && line.starts_with("- "));
        !attached && words(line).any(|w| !w.starts_with("http://") && !w.starts_with("https://"))
    })
}

/// The latest refresh asked for each task, so an older one that finishes late is dropped. Each refresh gets a number
/// of its own, which never repeats.
#[derive(Debug, Clone)]
pub struct Refreshes {
    next: u64,
    latest: HashMap<String, u64>,
}

impl Default for Refreshes {
    fn default() -> Self {
        Refreshes {
            next: 1,
            latest: HashMap::new(),
        }
    }
}

impl Refreshes {
    /// Start a refresh of a task's title: its number, which is now the latest.
    pub fn begin(&mut self, task: &str) -> u64 {
        let n = self.next;
        self.next += 1;
        self.latest.insert(task.to_owned(), n);
        n
    }

    /// End a refresh: whether it's still the latest one asked for the task.
    pub fn end(&mut self, task: &str, id: u64) -> bool {
        let is = self.latest.get(task) == Some(&id);
        if is {
            self.latest.remove(task);
        }
        is
    }
}

//! The completion hook: as the text or the caret changes, the owner of a field is asked what to offer at the caret
//! (the composer's `@` projects and tasks, the new task dialog's `/`, `#`, `in:`… tokens, a workflow template's
//! `{{…}}` values), and the field shows it in a list anchored at the caret: Up and Down light an item, Enter or Tab
//! picks it, Escape closes the list until the text changes, a click picks.
//!
//! What's typed is found by the owner's [`CompletionSource`]; [`ref_typed`]/[`ref_pick`] and
//! [`template_typed`]/[`template_pick`] are apps/web's `refCompletion.ts` and `templateCompletion.ts` for it.

use std::ops::Range;

use gpui::{Hsla, Pixels, SharedString};

/// One thing the list offers.
#[derive(Clone, Debug, PartialEq)]
pub struct CompletionItem {
    /// What it puts in, as the list shows it, in the accent colour and mono (`/plan`, `HA-12`).
    pub code: SharedString,
    /// Its name, after the code.
    pub label: SharedString,
    /// A note at the end of the row, fainter (a task's status and project).
    pub detail: Option<SharedString>,
    /// What it says when pointed at (`title`).
    pub title: Option<SharedString>,
    /// An icon before the code: an SVG asset's path and its colour.
    pub icon: Option<(SharedString, Hsla)>,
    /// The text put in place of [`Completions::range`] when it's picked.
    pub insert: String,
}

impl CompletionItem {
    pub fn new(
        code: impl Into<SharedString>,
        label: impl Into<SharedString>,
        insert: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            label: label.into(),
            detail: None,
            title: None,
            icon: None,
            insert: insert.into(),
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn icon(mut self, path: impl Into<SharedString>, color: impl Into<Hsla>) -> Self {
        self.icon = Some((path.into(), color.into()));
        self
    }
}

/// What to offer at the caret.
#[derive(Clone, Debug, PartialEq)]
pub struct Completions {
    /// The text a pick replaces (the `@` and what's typed after it), as byte offsets. The list is anchored at its start.
    pub range: Range<usize>,
    pub items: Vec<CompletionItem>,
    /// A heading over the items ("Type, label or command"), in small capitals.
    pub title: Option<SharedString>,
    /// The list's width (the new task dialog's is 18rem, the `@` list 26rem).
    pub width: Pixels,
    /// Where the caret goes after a pick, from the start of `range`; `None` is after the inserted text.
    pub caret: Option<usize>,
    /// The list goes under the caret's whole line (the `@` list's `caretRect` in the new task dialog, whose lines are
    /// taller than its text) rather than under its text (the token list's marker).
    pub below_line: bool,
    /// The list's accessible name (`aria-label`: "Projects and tasks", the token list's "Where it goes"…).
    pub name: Option<SharedString>,
    /// Enter starts a new line rather than picking, unless an item was arrowed to (a word prefix with nothing after
    /// it yet, `in:`, which is often just English); Tab still picks.
    pub enter_breaks: bool,
}

/// The owner's side of the hook: called with the text and the caret (a byte offset) whenever either changes while
/// the field is focused; `None` (or no items) closes the list.
pub type CompletionSource = Box<dyn Fn(&str, usize) -> Option<Completions>>;

/// `[\w.:-]` as JavaScript's regular expressions have `\w` (ASCII).
fn ref_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-')
}

/// The `@` being typed at `caret`, as refCompletion.ts's `refTyped`: where it starts, what's typed after it, and where
/// the word ends. Not one in a word (`me@x.io`).
pub fn ref_typed(text: &str, caret: usize) -> Option<(Range<usize>, String)> {
    let before = text.get(..caret)?;
    let tail = before.len()
        - before
            .chars()
            .rev()
            .take_while(|&c| ref_char(c))
            .map(char::len_utf8)
            .sum::<usize>();
    // The `@` is just before the run of key chars; the char before it, if any, is a space or an opening bracket/quote.
    let at = tail.checked_sub(1)?;
    if before.as_bytes()[at] != b'@' {
        return None;
    }
    let prev = before[..at].chars().next_back();
    if prev.is_some_and(|c| !(c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\''))) {
        return None;
    }
    let rest: usize = text[caret..]
        .chars()
        .take_while(|&c| ref_char(c))
        .map(char::len_utf8)
        .sum();
    Some((at..caret + rest, before[tail..].to_string()))
}

/// What picking `value` for the `@` word at `range` puts in its place (refCompletion.ts's `refPick`): the value and a
/// space, unless one follows; answers the text to insert over `range` and where the caret goes after it.
pub fn ref_pick(text: &str, range: &Range<usize>, value: &str) -> (String, usize) {
    let after = &text[range.end.min(text.len())..];
    let space = if after.starts_with([' ', '\t']) {
        ""
    } else {
        " "
    };
    (format!("{value}{space}"), value.len() + 1)
}

/// The `{{` being typed at `caret` (templateCompletion.ts's `templateTyped`): where it starts and what's typed after it.
pub fn template_typed(text: &str, caret: usize) -> Option<(usize, String)> {
    let before = text.get(..caret)?;
    let start = before.rfind("{{")?;
    let query = &before[start + 2..];
    let trimmed = query.trim_start();
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return None;
    }
    Some((start, query.trim().to_string()))
}

/// The range picking a value replaces (templateCompletion.ts's `templatePick`): from the `{{` at `start` to the caret,
/// and a `}}` already after it taken in. The text to put there is `{{name}}`.
pub fn template_pick(text: &str, caret: usize, start: usize) -> Range<usize> {
    let after = &text[caret..];
    let word: usize = after
        .chars()
        .take_while(|&c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        .map(char::len_utf8)
        .sum();
    let spaces: usize = after[word..]
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(char::len_utf8)
        .sum();
    let end = if after[word + spaces..].starts_with("}}") {
        caret + word + spaces + 2
    } else {
        caret
    };
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_typed_finds_the_at_word() {
        assert_eq!(ref_typed("@", 1), Some((0..1, String::new())));
        assert_eq!(ref_typed("see @HA-1", 9), Some((4..9, "HA-1".into())));
        // The word goes on past the caret.
        assert_eq!(ref_typed("see @HA-12 now", 7), Some((4..10, "HA".into())));
        assert_eq!(ref_typed("(@work:SD", 9), Some((1..9, "work:SD".into())));
        // Not in a word, nor after something that isn't a key char.
        assert_eq!(ref_typed("me@x.io", 7), None);
        assert_eq!(ref_typed("@a b", 4), None);
        assert_eq!(ref_typed("@a/b", 4), None);
        assert_eq!(ref_typed("é @x", 5), Some((3..5, "x".into())));
    }

    #[test]
    fn ref_pick_adds_a_space_unless_one_follows() {
        let text = "see @HA now";
        let (range, _) = ref_typed(text, 7).unwrap();
        assert_eq!(ref_pick(text, &range, "HA-12"), ("HA-12".into(), 6));
        let text = "see @HA";
        let (range, _) = ref_typed(text, 7).unwrap();
        assert_eq!(ref_pick(text, &range, "HA-12"), ("HA-12 ".into(), 6));
    }

    #[test]
    fn template_typed_and_pick() {
        assert_eq!(template_typed("Fix {{ta", 8), Some((4, "ta".into())));
        assert_eq!(
            template_typed("Fix {{ task.k", 13),
            Some((4, "task.k".into()))
        );
        assert_eq!(template_typed("Fix {{a}} b", 11), None);
        assert_eq!(template_typed("no braces", 9), None);
        let text = "Fix {{ta}} now";
        assert_eq!(template_pick(text, 8, 4), 4..10);
        assert_eq!(template_pick("Fix {{ta", 8, 4), 4..8);
        assert_eq!(template_pick("Fix {{task}}", 7, 4), 4..12);
    }
}

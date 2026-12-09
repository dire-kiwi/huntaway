//! The text of an input, its selection and its undo history, on a [`ropey::Rope`]. No GPUI: what a keystroke does to
//! the text is decided here and tested on its own; the views (input.rs) only map keys and the mouse to these calls.
//!
//! Offsets are UTF-8 byte offsets into the text, always on a `char` boundary. The platform's text input (IME) speaks
//! UTF-16, as the browser does: [`Buffer::to_utf16`] and [`Buffer::from_utf16`] convert. A maximum length counts UTF-16
//! code units, as HTML's `maxlength` does.

use std::borrow::Cow;
use std::ops::Range;

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

/// A selection: `anchor` is where it started, `head` where the caret is. Empty when they're the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head }
    }

    /// The selected text's range, start first.
    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// Whether the caret is at the start (it was made leftwards, or upwards).
    pub fn reversed(&self) -> bool {
        self.head < self.anchor
    }
}

/// What made an edit, which decides whether undo takes it back with the edits before it: a run of typing (or of
/// Backspace, or of Delete) is undone at once, as in a browser's text field, until the caret is moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// Typed text, at the caret.
    Typing,
    /// An input method's composition, and the text it commits.
    Composition,
    DeleteBackward,
    DeleteForward,
    /// A paste, a cut, a completion picked, the owner's edit: undone on its own.
    Other,
}

/// `old` at `at` replaced by `new`.
#[derive(Clone, Debug)]
struct Edit {
    at: usize,
    old: String,
    new: String,
}

#[derive(Clone, Debug)]
struct Group {
    kind: EditKind,
    edits: Vec<Edit>,
    before: Selection,
    after: Selection,
}

/// How many undo steps are kept.
const UNDO_LIMIT: usize = 1000;

/// What a character is, for word motions and double-click.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Punct,
    Newline,
}

fn class(c: char) -> Class {
    if c == '\n' {
        Class::Newline
    } else if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// The text of a field, its selection, the input method's marked (composing) text and undo.
#[derive(Clone, Debug)]
pub struct Buffer {
    rope: Rope,
    selection: Selection,
    marked: Option<Range<usize>>,
    undo: Vec<Group>,
    redo: Vec<Group>,
    /// Whether the last undo group takes the next edit of its kind.
    open: bool,
    /// Whether the text may have line breaks; a single-line field drops them from what's typed or pasted.
    multiline: bool,
    /// The most UTF-16 code units typing or pasting may make it (HTML's `maxlength`).
    max_len: Option<usize>,
    /// Whether it takes only a number's characters, as Chromium's `type="number"` does.
    number: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new("", false)
    }
}

impl Buffer {
    pub fn new(text: &str, multiline: bool) -> Self {
        let mut b = Self {
            rope: Rope::new(),
            selection: Selection::default(),
            marked: None,
            undo: Vec::new(),
            redo: Vec::new(),
            open: false,
            multiline,
            max_len: None,
            number: false,
        };
        b.set_text(text);
        b
    }

    pub fn multiline(&self) -> bool {
        self.multiline
    }

    pub fn max_len(&self) -> Option<usize> {
        self.max_len
    }

    pub fn set_max_len(&mut self, max: Option<usize>) {
        self.max_len = max;
    }

    pub fn is_number(&self) -> bool {
        self.number
    }

    pub fn set_number(&mut self, number: bool) {
        self.number = number;
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// The length in bytes.
    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len_bytes() == 0
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        let range = self.clamp_range(range);
        self.rope.byte_slice(range).to_string()
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn selected_text(&self) -> String {
        self.slice(self.selection.range())
    }

    /// Where the caret is (the selection's head).
    pub fn cursor(&self) -> usize {
        self.selection.head
    }

    /// The input method's text being composed, if any.
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Replaces all of the text, as the owner sets it: the caret goes to the end and undo starts again.
    pub fn set_text(&mut self, text: &str) {
        let text = self.sanitize(text);
        self.rope = Rope::from_str(&text);
        self.selection = Selection::caret(self.len());
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        self.open = false;
    }

    // Offsets.

    /// `offset` within the text and on a char boundary (the start of the char it is in).
    pub fn clamp(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        self.rope.char_to_byte(self.rope.byte_to_char(offset))
    }

    fn clamp_range(&self, range: Range<usize>) -> Range<usize> {
        let (a, b) = (self.clamp(range.start), self.clamp(range.end));
        a.min(b)..a.max(b)
    }

    pub fn len_utf16(&self) -> usize {
        self.rope.len_utf16_cu()
    }

    pub fn to_utf16(&self, offset: usize) -> usize {
        self.rope
            .char_to_utf16_cu(self.rope.byte_to_char(offset.min(self.len())))
    }

    pub fn from_utf16(&self, offset: usize) -> usize {
        let offset = offset.min(self.len_utf16());
        self.rope.char_to_byte(self.rope.utf16_cu_to_char(offset))
    }

    pub fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.to_utf16(range.start)..self.to_utf16(range.end)
    }

    pub fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.from_utf16(range.start)..self.from_utf16(range.end)
    }

    /// The char starting at `offset`.
    pub fn char_at(&self, offset: usize) -> Option<char> {
        (offset < self.len()).then(|| self.rope.char(self.rope.byte_to_char(offset)))
    }

    /// The char ending at `offset`.
    pub fn char_before(&self, offset: usize) -> Option<char> {
        let c = self.rope.byte_to_char(offset.min(self.len()));
        (c > 0).then(|| self.rope.char(c - 1))
    }

    /// The logical line (paragraph) `offset` is in: its start, and its end before the line break.
    pub fn line_range(&self, offset: usize) -> Range<usize> {
        let offset = self.clamp(offset);
        let line = self.rope.byte_to_line(offset);
        let start = self.rope.line_to_byte(line);
        let mut end = if line + 1 < self.rope.len_lines() {
            self.rope.line_to_byte(line + 1)
        } else {
            self.len()
        };
        if end > start && self.char_before(end) == Some('\n') {
            end -= 1;
        }
        start..end
    }

    /// The logical lines' starts: the line index of `offset`, and the number of lines.
    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.byte_to_line(self.clamp(offset))
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// Line `line`'s text, without its line break.
    pub fn line(&self, line: usize) -> String {
        let mut s = self.rope.line(line).to_string();
        if s.ends_with('\n') {
            s.pop();
        }
        s
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_byte(line)
    }

    // Motions.

    /// The grapheme boundary before `offset`.
    pub fn prev_grapheme(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        if offset == 0 {
            return 0;
        }
        let line = self.rope.byte_to_line(offset - 1);
        let start = self.rope.line_to_byte(line);
        let text = self.rope.line(line).to_string();
        text.grapheme_indices(true)
            .map(|(i, _)| start + i)
            .rfind(|&i| i < offset)
            .unwrap_or(start)
    }

    /// The grapheme boundary after `offset`.
    pub fn next_grapheme(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        if offset >= self.len() {
            return self.len();
        }
        let line = self.rope.byte_to_line(offset);
        let start = self.rope.line_to_byte(line);
        let text = self.rope.line(line).to_string();
        text.grapheme_indices(true)
            .map(|(i, _)| start + i)
            .find(|&i| i > offset)
            .unwrap_or(start + text.len())
    }

    /// Where Ctrl+Left (Alt+Left on a Mac) goes from `offset`: back over spaces and punctuation, then to the start of
    /// the word before.
    pub fn word_start(&self, offset: usize) -> usize {
        let mut c = self.rope.byte_to_char(self.clamp(offset));
        let mut chars = self.rope.chars_at(c);
        let mut in_word = false;
        while let Some(ch) = chars.prev() {
            let word = class(ch) == Class::Word;
            if in_word && !word {
                break;
            }
            in_word |= word;
            c -= 1;
        }
        self.rope.char_to_byte(c)
    }

    /// Where Ctrl+Right (Alt+Right on a Mac) goes from `offset`: over spaces and punctuation, then to the end of the
    /// word after.
    pub fn word_end(&self, offset: usize) -> usize {
        let mut c = self.rope.byte_to_char(self.clamp(offset));
        let mut chars = self.rope.chars_at(c);
        let mut in_word = false;
        for ch in chars.by_ref() {
            let word = class(ch) == Class::Word;
            if in_word && !word {
                break;
            }
            in_word |= word;
            c += 1;
        }
        self.rope.char_to_byte(c)
    }

    /// What a double-click at `offset` selects: the word there, or the run of spaces or of punctuation.
    pub fn word_range(&self, offset: usize) -> Range<usize> {
        let offset = self.clamp(offset);
        let after = self.char_at(offset).map(class);
        let before = self.char_before(offset).map(class);
        // The char after the click, unless it's a line break or the end, or the one before is a word and it isn't.
        let want = match (before, after) {
            (Some(Class::Word), Some(c)) if c != Class::Word => Class::Word,
            (Some(b), None | Some(Class::Newline)) if b != Class::Newline => b,
            (_, Some(Class::Newline)) | (_, None) => return offset..offset,
            (_, Some(c)) => c,
        };
        let c = self.rope.byte_to_char(offset);
        let mut start = c;
        let mut back = self.rope.chars_at(c);
        while let Some(ch) = back.prev() {
            if class(ch) != want {
                break;
            }
            start -= 1;
        }
        let mut end = c;
        for ch in self.rope.chars_at(c) {
            if class(ch) != want {
                break;
            }
            end += 1;
        }
        self.rope.char_to_byte(start)..self.rope.char_to_byte(end)
    }

    // Selection.

    /// Puts the caret at `offset`, which ends the run of typing undo takes back at once.
    pub fn move_to(&mut self, offset: usize) {
        self.selection = Selection::caret(self.clamp(offset));
        self.open = false;
    }

    /// Moves the selection's head to `offset`, keeping its anchor.
    pub fn select_to(&mut self, offset: usize) {
        self.selection.head = self.clamp(offset);
        self.open = false;
    }

    pub fn select(&mut self, selection: Selection) {
        self.selection = Selection::new(self.clamp(selection.anchor), self.clamp(selection.head));
        self.open = false;
    }

    pub fn select_all(&mut self) {
        self.select(Selection::new(0, self.len()));
    }

    /// Ends the run of edits undo takes back at once.
    pub fn close_undo_group(&mut self) {
        self.open = false;
    }

    // Edits.

    /// `text` as this buffer holds it: line breaks as `\n`, and none in a single-line field (HTML strips them); only a
    /// number's characters in a number's.
    pub(crate) fn sanitize<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if self.number {
            let of = |c: &char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E');
            return if text.chars().all(|c| of(&c)) {
                Cow::Borrowed(text)
            } else {
                Cow::Owned(text.chars().filter(of).collect())
            };
        }
        if !text.contains('\r') && (self.multiline || !text.contains('\n')) {
            return Cow::Borrowed(text);
        }
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        Cow::Owned(if self.multiline {
            text
        } else {
            text.replace('\n', "")
        })
    }

    /// Replaces `range` with `text`, put through the line-break and maximum-length rules, and puts the caret after it.
    /// Answers the range the inserted text took, or `None` when nothing changed.
    pub fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        kind: EditKind,
    ) -> Option<Range<usize>> {
        let range = self.clamp_range(range);
        let text = self.sanitize(text);
        let mut text: &str = &text;
        if let Some(max) = self.max_len {
            let removed = self.to_utf16(range.end) - self.to_utf16(range.start);
            let room = max.saturating_sub(self.len_utf16() - removed);
            let mut units = 0;
            let mut end = 0;
            for (i, ch) in text.char_indices() {
                if units + ch.len_utf16() > room {
                    break;
                }
                units += ch.len_utf16();
                end = i + ch.len_utf8();
            }
            text = &text[..end];
        }
        if range.is_empty() && text.is_empty() {
            return None;
        }
        let before = self.selection;
        let old = self.slice(range.clone());
        self.splice(range.start, old.len(), text);
        let after = Selection::caret(range.start + text.len());
        self.selection = after;
        self.marked = None;
        self.record(
            kind,
            Edit {
                at: range.start,
                old,
                new: text.to_string(),
            },
            before,
            after,
        );
        Some(range.start..range.start + text.len())
    }

    /// The owner's edit (a completion picked, a value put in): undone on its own.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str) -> Option<Range<usize>> {
        self.replace(range, text, EditKind::Other)
    }

    fn splice(&mut self, at: usize, old_len: usize, new: &str) {
        let start = self.rope.byte_to_char(at);
        let end = self.rope.byte_to_char(at + old_len);
        self.rope.remove(start..end);
        self.rope.insert(start, new);
    }

    fn record(&mut self, kind: EditKind, edit: Edit, before: Selection, after: Selection) {
        self.redo.clear();
        if self.open
            && let Some(last) = self.undo.last_mut()
            && last.kind == kind
            && let Some(prev) = last.edits.last()
        {
            let joins = match kind {
                EditKind::Typing => edit.old.is_empty() && prev.at + prev.new.len() == edit.at,
                EditKind::Composition => true,
                EditKind::DeleteBackward => {
                    edit.new.is_empty() && edit.at + edit.old.len() == prev.at
                }
                EditKind::DeleteForward => edit.new.is_empty() && edit.at == prev.at,
                EditKind::Other => false,
            };
            if joins {
                last.edits.push(edit);
                last.after = after;
                return;
            }
        }
        self.undo.push(Group {
            kind,
            edits: vec![edit],
            before,
            after,
        });
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.open = kind != EditKind::Other;
    }

    /// Takes back the last run of edits; false when there's none.
    pub fn undo(&mut self) -> bool {
        let Some(group) = self.undo.pop() else {
            return false;
        };
        for e in group.edits.iter().rev() {
            self.splice(e.at, e.new.len(), &e.old);
        }
        self.selection = group.before;
        self.marked = None;
        self.open = false;
        self.redo.push(group);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(group) = self.redo.pop() else {
            return false;
        };
        for e in &group.edits {
            self.splice(e.at, e.old.len(), &e.new);
        }
        self.selection = group.after;
        self.marked = None;
        self.open = false;
        self.undo.push(group);
        true
    }

    /// Types `text` over the selection (or the marked text).
    pub fn insert(&mut self, text: &str) -> bool {
        let (range, kind) = match self.marked.take() {
            Some(marked) => (marked, EditKind::Composition),
            None => (self.selection.range(), EditKind::Typing),
        };
        // Typing over a selection starts a run of its own.
        if !self.selection.is_empty() {
            self.open = false;
        }
        self.replace(range, text, kind).is_some()
    }

    /// Backspace: the selection, or the grapheme before the caret.
    pub fn delete_backward(&mut self) -> bool {
        if !self.selection.is_empty() {
            return self
                .replace(self.selection.range(), "", EditKind::Other)
                .is_some();
        }
        let at = self.cursor();
        self.replace(self.prev_grapheme(at)..at, "", EditKind::DeleteBackward)
            .is_some()
    }

    /// Delete: the selection, or the grapheme after the caret.
    pub fn delete_forward(&mut self) -> bool {
        if !self.selection.is_empty() {
            return self
                .replace(self.selection.range(), "", EditKind::Other)
                .is_some();
        }
        let at = self.cursor();
        let next = self.next_grapheme(at);
        self.replace(at..next, "", EditKind::DeleteForward)
            .is_some()
    }

    /// Deletes the selection, or from the caret to `to`.
    pub fn delete_to(&mut self, to: usize) -> bool {
        let range = if self.selection.is_empty() {
            let at = self.cursor();
            at.min(to)..at.max(to)
        } else {
            self.selection.range()
        };
        self.replace(range, "", EditKind::Other).is_some()
    }

    // The input method.

    /// The input method's composing text (`replace_and_mark_text_in_range`): `text` over `range` (else the marked
    /// text, else the selection), marked, with the selection at `selected` (UTF-16 units within the inserted text, as
    /// the platform gives it), else after it.
    pub fn compose(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) {
        let range = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.range());
        let start = self.clamp(range.start.min(range.end));
        let inserted = self
            .replace(range, text, EditKind::Composition)
            .unwrap_or(start..start);
        self.marked = (!inserted.is_empty()).then(|| inserted.clone());
        if let Some(sel) = selected {
            let (start16, end16) = (self.to_utf16(inserted.start), self.to_utf16(inserted.end));
            let at = |u: usize| self.from_utf16((start16 + u).min(end16));
            self.selection = Selection::new(at(sel.start), at(sel.end));
        }
    }

    /// The input method's committed text (`replace_text_in_range`): `text` over `range`, else the marked text, else
    /// the selection.
    pub fn commit(&mut self, range: Option<Range<usize>>, text: &str) -> bool {
        let composing = self.marked.is_some();
        let range = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.range());
        if !composing && !self.selection.is_empty() {
            self.open = false;
        }
        let kind = if composing {
            EditKind::Composition
        } else {
            EditKind::Typing
        };
        let done = self.replace(range, text, kind).is_some();
        self.marked = None;
        done
    }

    /// Ends the composition, keeping its text.
    pub fn unmark(&mut self) {
        self.marked = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Buffer {
        let mut b = Buffer::new("", true);
        for ch in text.chars() {
            b.insert(&ch.to_string());
        }
        b
    }

    #[test]
    fn typing_puts_the_caret_after_it() {
        let b = typed("héllo");
        assert_eq!(b.text(), "héllo");
        assert_eq!(b.selection(), Selection::caret(6));
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut b = Buffer::new("hello world", false);
        b.select(Selection::new(6, 11));
        b.insert("there");
        assert_eq!(b.text(), "hello there");
        assert_eq!(b.cursor(), 11);
    }

    #[test]
    fn a_run_of_typing_is_undone_at_once() {
        let mut b = typed("abc");
        b.move_to(0);
        b.insert("x");
        b.insert("y");
        assert_eq!(b.text(), "xyabc");
        assert!(b.undo());
        assert_eq!(b.text(), "abc");
        assert_eq!(b.selection(), Selection::caret(0));
        assert!(b.undo());
        assert_eq!(b.text(), "");
        assert!(!b.undo());
        assert!(b.redo());
        assert_eq!(b.text(), "abc");
        assert_eq!(b.cursor(), 3);
        assert!(b.redo());
        assert_eq!(b.text(), "xyabc");
        assert_eq!(b.cursor(), 2);
        assert!(!b.redo());
    }

    #[test]
    fn backspaces_group_and_typing_after_them_does_not_join() {
        let mut b = typed("hello");
        b.delete_backward();
        b.delete_backward();
        assert_eq!(b.text(), "hel");
        b.insert("p");
        assert_eq!(b.text(), "help");
        b.undo();
        assert_eq!(b.text(), "hel");
        b.undo();
        assert_eq!(b.text(), "hello");
        b.undo();
        assert_eq!(b.text(), "");
    }

    #[test]
    fn a_new_edit_clears_redo() {
        let mut b = typed("ab");
        b.undo();
        assert!(b.can_redo());
        b.insert("c");
        assert!(!b.can_redo());
    }

    #[test]
    fn deletes_take_whole_graphemes() {
        let mut b = Buffer::new("a👍🏽b", false);
        b.move_to(b.len() - 1);
        b.delete_backward();
        assert_eq!(b.text(), "ab");
        let mut b = Buffer::new("e\u{301}x", false);
        b.move_to(0);
        b.delete_forward();
        assert_eq!(b.text(), "x");
    }

    #[test]
    fn grapheme_motions_cross_line_breaks() {
        let b = Buffer::new("ab\ncd", true);
        assert_eq!(b.next_grapheme(2), 3);
        assert_eq!(b.prev_grapheme(3), 2);
        assert_eq!(b.prev_grapheme(0), 0);
        assert_eq!(b.next_grapheme(5), 5);
    }

    #[test]
    fn word_motions() {
        let b = Buffer::new("foo.bar  baz_1 (x)", false);
        assert_eq!(b.word_end(0), 3);
        assert_eq!(b.word_end(3), 7);
        assert_eq!(b.word_end(7), 14);
        assert_eq!(b.word_end(14), 17);
        assert_eq!(b.word_end(18), 18);
        assert_eq!(b.word_start(18), 16);
        assert_eq!(b.word_start(14), 9);
        assert_eq!(b.word_start(9), 4);
        assert_eq!(b.word_start(3), 0);
        assert_eq!(b.word_start(0), 0);
    }

    #[test]
    fn word_motions_cross_lines() {
        let b = Buffer::new("one\ntwo", true);
        assert_eq!(b.word_end(3), 7);
        assert_eq!(b.word_start(4), 0);
    }

    #[test]
    fn double_click_ranges() {
        let b = Buffer::new("say hello,  world\nnext", true);
        assert_eq!(b.word_range(5), 4..9);
        assert_eq!(b.word_range(4), 4..9);
        // At a word's end: the word.
        assert_eq!(b.word_range(9), 4..9);
        assert_eq!(b.word_range(10), 10..12);
        assert_eq!(b.word_range(17), 12..17);
        assert_eq!(b.word_range(18), 18..22);
        assert_eq!(b.word_range(22), 18..22);
    }

    #[test]
    fn line_ranges() {
        let b = Buffer::new("one\ntwo\n", true);
        assert_eq!(b.line_range(1), 0..3);
        assert_eq!(b.line_range(3), 0..3);
        assert_eq!(b.line_range(4), 4..7);
        assert_eq!(b.line_range(8), 8..8);
        assert_eq!(b.line_count(), 3);
        assert_eq!(b.line(1), "two");
    }

    #[test]
    fn a_single_line_field_drops_line_breaks() {
        let mut b = Buffer::new("a\nb", false);
        assert_eq!(b.text(), "ab");
        b.insert("c\r\nd");
        assert_eq!(b.text(), "abcd");
        let mut m = Buffer::new("", true);
        m.insert("x\r\ny\rz");
        assert_eq!(m.text(), "x\ny\nz");
    }

    #[test]
    fn max_length_counts_utf16_and_cuts_what_is_pasted() {
        let mut b = Buffer::new("", false);
        b.set_max_len(Some(5));
        b.replace(0..0, "ab😀cd", EditKind::Other);
        assert_eq!(b.text(), "ab😀c");
        assert!(!b.insert("x"));
        assert_eq!(b.text(), "ab😀c");
        // Replacing a selection makes room.
        b.select(Selection::new(0, 2));
        b.insert("xyz");
        assert_eq!(b.text(), "xy😀c");
        let mut b = Buffer::new("abcd", false);
        b.set_max_len(Some(5));
        b.insert("😀");
        assert_eq!(b.text(), "abcd");
    }

    #[test]
    fn utf16_offsets() {
        let b = Buffer::new("e🙂漢", false);
        assert_eq!(b.len_utf16(), 4);
        assert_eq!(b.to_utf16(5), 3);
        assert_eq!(b.from_utf16(3), 5);
        assert_eq!(b.from_utf16(99), 8);
        assert_eq!(b.range_from_utf16(&(1..3)), 1..5);
    }

    #[test]
    fn composition_is_marked_and_undone_with_what_it_commits() {
        let mut b = typed("A");
        b.move_to(1);
        b.compose(None, "k", None);
        assert_eq!(b.marked(), Some(1..2));
        b.compose(None, "かn", Some(1..1));
        assert_eq!(b.text(), "Aかn");
        assert_eq!(b.marked(), Some(1..5));
        // One UTF-16 unit in: after the か.
        assert_eq!(b.selection(), Selection::caret(4));
        b.commit(None, "漢");
        assert_eq!(b.text(), "A漢");
        assert_eq!(b.marked(), None);
        assert_eq!(b.cursor(), 4);
        b.undo();
        assert_eq!(b.text(), "A");
    }

    #[test]
    fn an_empty_composition_unmarks() {
        let mut b = Buffer::new("AZ", false);
        b.move_to(1);
        b.compose(None, "x", None);
        b.compose(None, "", Some(0..0));
        assert_eq!(b.text(), "AZ");
        assert_eq!(b.marked(), None);
        assert_eq!(b.cursor(), 1);
    }

    #[test]
    fn the_owners_edits_undo_alone() {
        let mut b = typed("hi @ta");
        b.replace_range(3..6, "HA-12 ");
        assert_eq!(b.text(), "hi HA-12 ");
        assert_eq!(b.cursor(), 9);
        b.insert("x");
        b.undo();
        b.undo();
        assert_eq!(b.text(), "hi @ta");
    }

    #[test]
    fn set_text_resets_undo() {
        let mut b = typed("abc");
        b.set_text("new");
        assert!(!b.can_undo());
        assert_eq!(b.cursor(), 3);
    }

    #[test]
    fn delete_to_deletes_the_selection_first() {
        let mut b = Buffer::new("one two three", false);
        b.move_to(7);
        b.delete_to(4);
        assert_eq!(b.text(), "one  three");
        b.select(Selection::new(0, 3));
        b.delete_to(10);
        assert_eq!(b.text(), "  three");
    }
}

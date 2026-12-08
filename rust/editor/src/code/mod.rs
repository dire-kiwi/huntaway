//! The code editor (HE-141, G4.3): what a guide's `editor` blocks are, in place of Monaco (apps/web's
//! `components/learning/guide/MonacoEditor.tsx` and `monaco.ts`). Zed's `editor` crate is GPL-3.0, so this is ours, on
//! the same [`Buffer`] as [`crate::TextInput`]: a file's lines with their numbers, coloured by the owner's highlighter
//! ([`Highlight`]), scrolled both ways, with what of Monaco a guide uses:
//!
//! - typing as Monaco types with its defaults ([`edit`]): the file's indentation detected, Tab and Shift+Tab on the
//!   selected lines, Enter keeping the indentation (one more after an open bracket), brackets and quotes closed and
//!   typed over, `}` on an empty line put under its opener, Ctrl+/ commenting lines, Home to the first character;
//! - the bracket at the caret and its match boxed, the current line lit, lines the owner marks ([`CodeEditor::set_marks`]),
//!   indent guides, the last empty line's number dimmed;
//! - find (Ctrl+F, Enter and Shift+Enter, F3, Escape), the matches lit;
//! - a language server's features through the owner's [`Features`]: a hover (with the diagnostics there), diagnostics
//!   as squiggles ([`CodeEditor::set_diagnostics`]), a completion list (Ctrl+Space, or as a word or a trigger character
//!   is typed: the same [`Completions`] as the fields' hook), and Ctrl+click or F12 for a definition.
//!
//! Not done, as a guide doesn't use them: several carets (Alt+click, Ctrl+D), folding, the minimap, moving lines,
//! word wrap. What changes the text is told with [`CodeEvent::Changed`], `typed` false when the owner put it in.

pub mod edit;
mod element;
#[cfg(test)]
mod tests;

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyView, App, AppContext, BoxShadow, ClickEvent, ClipboardItem, Context, CursorStyle, Entity,
    EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task,
    UTF16Selection, Window, actions, anchored, deferred, div, point, prelude::FluentBuilder, px,
    rgb, rgba,
};

use crate::buffer::{Buffer, EditKind, Selection};
use crate::completion::CompletionItem;
use crate::input::*;
use crate::style::{InputStyle, MONO, MenuColors, SANS, colors};
use crate::{InputEvent, Keys, TextInput};

pub use edit::Indent;
use element::{CodeElement, CodeLayout};

/// The key context the code editor's bindings are in.
pub const CODE_CONTEXT: &str = "CodeEditor";

actions!(
    code_editor,
    [
        IndentLines,
        OutdentLines,
        ToggleComment,
        OpenFind,
        FindNext,
        FindPrevious,
        ShowCompletions,
        GoToDefinition,
        SmartHome,
        SelectSmartHome,
    ]
);

/// Binds the code editor's keys (call once at start, after [`crate::bind_keys`]): a text field's motions and edits,
/// and its own (Tab, Shift+Tab, Ctrl+/, Ctrl+F, F3, Ctrl+Space, F12).
pub fn bind_code_keys(cx: &mut App) {
    let mut keys = crate::keys_in(cx, CODE_CONTEXT);
    let c = Some(CODE_CONTEXT);
    let mac = matches!(
        cx.platform_info().os,
        gpui::OperatingSystem::Mac | gpui::OperatingSystem::Ios
    );
    let (slash, find) = if mac {
        ("cmd-/", "cmd-f")
    } else {
        ("ctrl-/", "ctrl-f")
    };
    keys.extend([
        KeyBinding::new("tab", IndentLines, c),
        KeyBinding::new("shift-tab", OutdentLines, c),
        KeyBinding::new(slash, ToggleComment, c),
        KeyBinding::new(find, OpenFind, c),
        KeyBinding::new("f3", FindNext, c),
        KeyBinding::new("shift-f3", FindPrevious, c),
        KeyBinding::new("ctrl-space", ShowCompletions, c),
        KeyBinding::new("f12", GoToDefinition, c),
        KeyBinding::new("home", SmartHome, c),
        KeyBinding::new("shift-home", SelectSmartHome, c),
    ]);
    // F3 and Shift+F3 in the find box too (its Enter and Shift+Enter are the field's, told as submits).
    let f = Some("CodeFind");
    keys.extend([
        KeyBinding::new("f3", FindNext, f),
        KeyBinding::new("shift-f3", FindPrevious, f),
    ]);
    cx.bind_keys(keys);
}

/// A run of a highlighted line: so many bytes in a colour (`0xrrggbb`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StyledRun {
    pub len: usize,
    pub color: u32,
    pub italic: bool,
    pub bold: bool,
}

/// The owner's highlighter: the text's lines as runs, or `None` to leave it plain.
pub type Highlight = Rc<dyn Fn(&str) -> Option<Vec<Vec<StyledRun>>>>;

/// How bad a diagnostic is (the protocol's numbers).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error = 1,
    Warning = 2,
    Information = 3,
    Hint = 4,
}

impl Severity {
    pub fn from_lsp(n: u64) -> Self {
        match n {
            1 => Self::Error,
            2 => Self::Warning,
            3 => Self::Information,
            _ => Self::Hint,
        }
    }

    /// Monaco's squiggle colours in a dark theme (`editorError.foreground`…).
    pub fn color(self) -> Hsla {
        match self {
            Self::Error => rgb(0xf14c4c).into(),
            Self::Warning => rgb(0xcca700).into(),
            Self::Information => rgb(0x3794ff).into(),
            Self::Hint => rgba(0xeeeeeeb3).into(),
        }
    }
}

/// What a language server said is wrong somewhere in the text.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    /// Byte offsets in the text.
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    /// The server or tool it came from (`clang`, `ts`).
    pub source: Option<String>,
}

/// What the editor asks its owner for: a language server's answers, about the text as it is now.
pub trait Features {
    /// What's at `offset`, drawn by the owner (Markdown); `None` for nothing to say.
    fn hover(&self, text: &str, offset: usize, cx: &mut App) -> Task<Option<AnyView>>;
    /// What may be typed at `offset`; `trigger` is the character that asked for it, if one did.
    fn completions(
        &self,
        text: &str,
        offset: usize,
        trigger: Option<char>,
        cx: &mut App,
    ) -> Task<Vec<CompletionItem>>;
    /// The characters that ask for completions as they're typed (`.`, `->`'s `>`).
    fn trigger_characters(&self) -> Vec<char> {
        vec!['.']
    }
    /// Shows the definition of what's at `offset` (Ctrl+click, F12): the owner moves the editor to it.
    fn definition(&self, text: &str, offset: usize, window: &mut Window, cx: &mut App);
}

/// What a code editor tells its owner (`cx.subscribe`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeEvent {
    /// The text changed: `typed` when the user changed it (typing, a paste, undo), not when the owner put text in.
    Changed {
        typed: bool,
    },
    SelectionChanged,
    Focused,
    Blurred,
}

/// How it looks: Monaco's options in MonacoEditor.tsx and monaco.ts's theme, in the board's colours.
#[derive(Clone, Debug)]
pub struct CodeStyle {
    pub font_family: SharedString,
    pub font_size: Pixels,
    pub line_height: Pixels,
    /// Above the first line and below the last.
    pub padding: Pixels,
    /// The fewest digits the line numbers have room for (`lineNumbersMinChars`).
    pub number_chars: usize,
    /// Between the numbers and the text (`lineDecorationsWidth`).
    pub decorations: Pixels,
    pub background: Hsla,
    pub text: Hsla,
    pub number: Hsla,
    pub number_active: Hsla,
    pub current_line: Hsla,
    pub caret: Hsla,
    pub selection: Hsla,
    pub selection_inactive: Hsla,
    pub indent_guide: Hsla,
    pub widget: Hsla,
    pub widget_border: Hsla,
    pub find_match: Hsla,
    pub find_current: Hsla,
}

impl CodeStyle {
    /// Its colours, those of palette `from` changed to `to`'s.
    fn repaint(&mut self, from: &colors::Palette, to: &colors::Palette) {
        for c in [
            &mut self.background,
            &mut self.text,
            &mut self.number,
            &mut self.number_active,
            &mut self.caret,
            &mut self.selection,
            &mut self.selection_inactive,
            &mut self.indent_guide,
            &mut self.widget,
            &mut self.widget_border,
        ] {
            *c = colors::moved(*c, from, to);
        }
    }
}

impl Default for CodeStyle {
    fn default() -> Self {
        CodeStyle {
            font_family: MONO.into(),
            font_size: px(12.5),
            line_height: px(19.),
            padding: px(6.),
            number_chars: 3,
            decorations: px(10.),
            background: colors::bg().into(),
            text: colors::fg().into(),
            number: colors::faint().into(),
            number_active: colors::muted().into(),
            current_line: rgba(0xffffff08).into(),
            caret: colors::accent().into(),
            selection: colors::alpha(colors::accent(), 0x55 as f32 / 255.),
            selection_inactive: colors::alpha(colors::accent(), 0x33 as f32 / 255.),
            indent_guide: colors::line().into(),
            widget: colors::panel_2().into(),
            widget_border: colors::line_strong().into(),
            find_match: rgba(0xea5c0055).into(),
            find_current: rgb(0x515c6a).into(),
        }
    }
}

/// A run of whole lines the owner marks (the lines a guide is about), with their background.
#[derive(Clone, Debug, PartialEq)]
pub struct LineMark {
    /// From 0, both included.
    pub first: usize,
    pub last: usize,
    pub color: Hsla,
}

#[derive(Clone, Debug)]
enum Drag {
    Chars,
    Words(Range<usize>),
    Lines(Range<usize>),
}

struct Find {
    input: Entity<TextInput>,
    matches: Vec<Range<usize>>,
    current: Option<usize>,
}

struct Hover {
    /// The word it's about.
    range: Range<usize>,
    view: Option<AnyView>,
    diagnostics: Vec<Diagnostic>,
    /// Where the mouse was, on the window.
    at: Point<Pixels>,
}

struct Menu {
    /// Everything the server offered, and the word typed so far.
    all: Vec<CompletionItem>,
    range: Range<usize>,
    lit: usize,
    shown: Vec<CompletionItem>,
}

/// The code editor: make one with `cx.new(|cx| CodeEditor::new(text, lang, window, cx))`.
pub struct CodeEditor {
    focus: FocusHandle,
    buffer: Buffer,
    lang: String,
    indent: Indent,
    read_only: bool,
    style: CodeStyle,
    /// The palette `style`'s colours are of.
    palette: colors::Palette,
    highlight: Option<Highlight>,
    /// The highlighter's runs, for `version`.
    highlighted: Option<(u64, Rc<Vec<Vec<StyledRun>>>)>,
    version: u64,
    marks: Vec<LineMark>,
    diagnostics: Vec<Diagnostic>,
    features: Option<Rc<dyn Features>>,
    /// The closers put in for an opener typed, which typing the closer goes over.
    over: Vec<usize>,
    find: Option<Find>,
    hover: Option<Hover>,
    hover_task: Option<Task<()>>,
    menu: Option<Menu>,
    menu_scroll: ScrollHandle,
    menu_task: Option<Task<()>>,
    pub(crate) layout: Option<CodeLayout>,
    pub(crate) scroll: Point<Pixels>,
    /// A line to show near the top on the next layout (`revealLineNearTop`), from 0.
    reveal: Option<usize>,
    autoscroll: bool,
    goal_x: Option<Pixels>,
    drag: Option<Drag>,
    caret_shown: bool,
    blink: Option<Task<()>>,
    was_focused: bool,
    hovered: bool,
    _subscriptions: Vec<gpui::Subscription>,
}

impl EventEmitter<CodeEvent> for CodeEditor {}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

const BLINK: Duration = Duration::from_millis(530);
/// How long the mouse rests on a word before its hover is asked for (Monaco's `hover.delay`).
const HOVER_DELAY: Duration = Duration::from_millis(300);

impl CodeEditor {
    /// An editor on `text` in `lang` (a language as the protocol names it: `c`, `typescript`…), its indentation
    /// detected from the text.
    pub fn new(text: &str, lang: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, window, cx| {
                this.focus_changed(true, window, cx)
            }),
            cx.on_blur(&focus, window, |this, window, cx| {
                this.focus_changed(false, window, cx)
            }),
        ];
        let mut buffer = Buffer::new(text, true);
        buffer.move_to(0);
        Self {
            focus,
            buffer,
            lang: lang.to_string(),
            indent: edit::detect_indent(text),
            read_only: false,
            style: CodeStyle::default(),
            palette: colors::palette(),
            highlight: None,
            highlighted: None,
            version: 0,
            marks: vec![],
            diagnostics: vec![],
            features: None,
            over: vec![],
            find: None,
            hover: None,
            hover_task: None,
            menu: None,
            menu_scroll: ScrollHandle::new(),
            menu_task: None,
            layout: None,
            scroll: Point::default(),
            reveal: None,
            autoscroll: false,
            goal_x: None,
            drag: None,
            caret_shown: true,
            blink: None,
            was_focused: false,
            hovered: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn with_highlight(mut self, highlight: Highlight) -> Self {
        self.highlight = Some(highlight);
        self
    }
    pub fn with_style(mut self, style: CodeStyle) -> Self {
        self.style = style;
        self.palette = colors::palette();
        self
    }
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    // Read.

    pub fn text(&self) -> String {
        self.buffer.text()
    }
    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }
    pub fn selection(&self) -> Selection {
        self.buffer.selection()
    }
    pub fn language(&self) -> &str {
        &self.lang
    }
    pub fn line_count(&self) -> usize {
        self.buffer.line_count()
    }
    pub fn indent(&self) -> Indent {
        self.indent
    }
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
    pub fn style(&self) -> &CodeStyle {
        &self.style
    }
    /// The lines selected, from 1, as a guide's question names them: a selection ending at a line's start doesn't take
    /// that line. `None` with nothing selected.
    pub fn selected_lines(&self) -> Option<(usize, usize)> {
        let sel = self.buffer.selection();
        if sel.is_empty() {
            return None;
        }
        let r = sel.range();
        let first = self.buffer.line_of(r.start);
        let mut last = self.buffer.line_of(r.end);
        if last > first && self.buffer.line_start(last) == r.end {
            last -= 1;
        }
        Some((first + 1, last + 1))
    }
    /// Whether the completion list is open, and what it shows.
    pub fn completion_items(&self) -> Option<&[CompletionItem]> {
        self.menu.as_ref().map(|m| m.shown.as_slice())
    }
    /// Whether a hover is shown.
    pub fn hover_shown(&self) -> bool {
        self.hover
            .as_ref()
            .is_some_and(|h| h.view.is_some() || !h.diagnostics.is_empty())
    }
    pub fn find_matches(&self) -> Option<usize> {
        self.find.as_ref().map(|f| f.matches.len())
    }

    // Change.

    /// Puts in another text (a file read again, reset, another file shown): not typing, so not [`CodeEvent::Changed`]'s
    /// `typed`. Undo starts again, the caret at the start.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer = Buffer::new(text, true);
        self.buffer.move_to(0);
        self.indent = edit::detect_indent(text);
        self.over.clear();
        self.diagnostics.clear();
        self.menu = None;
        self.hover = None;
        self.scroll = Point::default();
        self.bump(false, cx);
    }
    pub fn set_language(&mut self, lang: &str, cx: &mut Context<Self>) {
        self.lang = lang.to_string();
        self.highlighted = None;
        cx.notify();
    }
    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        self.read_only = read_only;
        cx.notify();
    }
    pub fn set_marks(&mut self, marks: Vec<LineMark>, cx: &mut Context<Self>) {
        if self.marks != marks {
            self.marks = marks;
            cx.notify();
        }
    }
    pub fn set_diagnostics(&mut self, diagnostics: Vec<Diagnostic>, cx: &mut Context<Self>) {
        self.diagnostics = diagnostics;
        cx.notify();
    }
    pub fn set_features(&mut self, features: Option<Rc<dyn Features>>) {
        self.features = features;
    }
    pub fn set_highlight(&mut self, highlight: Option<Highlight>, cx: &mut Context<Self>) {
        self.highlight = highlight;
        self.highlighted = None;
        cx.notify();
    }
    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.buffer.select(selection);
        self.moved(cx);
    }
    /// Shows line `line` (from 0) near the top, as Monaco's `revealLineNearTop`: a gap of five lines (or a fifth of the
    /// height) above it where it can, and never past the text.
    pub fn reveal_line_near_top(&mut self, line: usize, cx: &mut Context<Self>) {
        self.reveal = Some(line);
        cx.notify();
    }
    /// Puts the caret at the start of line `line` (from 0).
    pub fn move_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let at = self
            .buffer
            .line_start(line.min(self.buffer.line_count().saturating_sub(1)));
        self.buffer.move_to(at);
        self.moved(cx);
    }
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    // For the element.

    pub(crate) fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus
    }
    pub(crate) fn caret_shown(&self) -> bool {
        self.caret_shown
    }
    pub(crate) fn take_autoscroll(&mut self) -> bool {
        std::mem::take(&mut self.autoscroll)
    }
    pub(crate) fn take_reveal(&mut self) -> Option<usize> {
        self.reveal.take()
    }
    pub(crate) fn marks(&self) -> &[LineMark] {
        &self.marks
    }
    pub(crate) fn find_ranges(&self) -> (Vec<Range<usize>>, Option<usize>) {
        self.find
            .as_ref()
            .map(|f| (f.matches.clone(), f.current))
            .unwrap_or_default()
    }
    pub(crate) fn laid_out(&mut self, layout: CodeLayout) {
        self.scroll = layout.scroll;
        self.layout = Some(layout);
    }
    pub(crate) fn hovered_now(&self) -> bool {
        self.hovered
    }

    /// The highlighter's runs for the text as it is now, worked out once a change.
    pub(crate) fn runs(&mut self) -> Option<Rc<Vec<Vec<StyledRun>>>> {
        let highlight = self.highlight.clone()?;
        if let Some((v, runs)) = &self.highlighted
            && *v == self.version
        {
            return Some(runs.clone());
        }
        let runs = Rc::new(highlight(&self.buffer.text()).unwrap_or_default());
        self.highlighted = Some((self.version, runs.clone()));
        Some(runs)
    }

    fn focus_changed(&mut self, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        if focused == self.was_focused {
            return;
        }
        self.was_focused = focused;
        if focused {
            self.start_blinking(cx);
            cx.emit(CodeEvent::Focused);
        } else {
            self.blink = None;
            self.menu = None;
            self.drag = None;
            self.buffer.unmark();
            cx.emit(CodeEvent::Blurred);
        }
        cx.notify();
    }

    fn start_blinking(&mut self, cx: &mut Context<Self>) {
        self.caret_shown = true;
        if crate::still_caret() {
            self.blink = None;
            return;
        }
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    this.caret_shown = !this.caret_shown;
                    cx.notify();
                }) else {
                    break;
                };
            }
        }));
    }

    /// After the text changed.
    fn bump(&mut self, typed: bool, cx: &mut Context<Self>) {
        self.version += 1;
        self.autoscroll = typed;
        self.goal_x = None;
        self.caret_shown = true;
        if self.was_focused {
            self.start_blinking(cx);
        }
        self.hover = None;
        if let Some(f) = &mut self.find {
            let q = f.input.read(cx).text();
            f.matches = edit::find_all(&self.buffer.text(), &q);
            f.current = f.current.filter(|c| *c < f.matches.len());
        }
        cx.emit(CodeEvent::Changed { typed });
        cx.notify();
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.autoscroll = true;
        self.goal_x = None;
        self.caret_shown = true;
        if self.was_focused {
            self.start_blinking(cx);
        }
        if let Some(m) = &self.menu {
            let c = self.buffer.cursor();
            if c < m.range.start || c > self.buffer.len() {
                self.menu = None;
            }
        }
        cx.emit(CodeEvent::SelectionChanged);
        cx.notify();
    }

    fn editable(&self) -> bool {
        !self.read_only
    }

    /// Keeps the closers put in for openers where they are after an edit at `at` that took `removed` bytes and put in
    /// `inserted`.
    fn shift_over(&mut self, at: usize, removed: usize, inserted: usize) {
        self.over.retain_mut(|p| {
            if *p >= at + removed {
                *p = *p + inserted - removed;
                true
            } else {
                *p < at
            }
        });
    }

    /// Makes `e`, an edit of the user's, and puts the selection where it says.
    fn apply(&mut self, e: edit::Edit, kind: EditKind, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let removed = e.range.len();
        let inserted = e.text.len();
        let at = e.range.start;
        if e.range.is_empty() && e.text.is_empty() {
            self.buffer
                .select(Selection::new(e.selection.0, e.selection.1));
            self.moved(cx);
            return;
        }
        if self.buffer.replace(e.range, &e.text, kind).is_some() {
            self.shift_over(at, removed, inserted);
            self.buffer
                .select(Selection::new(e.selection.0, e.selection.1));
            self.bump(true, cx);
        }
    }

    fn edit_with(&mut self, f: impl FnOnce(&mut Buffer) -> bool, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let before = self.buffer.text();
        if f(&mut self.buffer) {
            // Where the text changed, to keep the closers in place.
            let after = self.buffer.text();
            let start = before
                .bytes()
                .zip(after.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            let tail = before[start..]
                .bytes()
                .rev()
                .zip(after[start..].bytes().rev())
                .take_while(|(a, b)| a == b)
                .count();
            self.shift_over(
                start,
                before.len() - start - tail,
                after.len() - start - tail,
            );
            self.bump(true, cx);
        }
    }

    // Typing.

    /// A character typed (not by the input method's composition): what Monaco's typing does with it.
    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let mut chars = text.chars();
        let one = match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        let sel = self.buffer.selection();
        let full = self.buffer.text();
        if let Some(ch) = one
            && let Some(e) = edit::typed(
                &full,
                (sel.anchor, sel.head),
                ch,
                &self.lang,
                self.indent,
                &self.over,
            )
        {
            let closes =
                e.text.chars().count() == 2 && e.selection.0 == e.range.start + ch.len_utf8();
            let close_at = e.range.start + ch.len_utf8();
            self.apply(e, EditKind::Other, cx);
            if closes {
                self.over.push(close_at);
            }
        } else {
            let range = sel.range();
            if self.buffer.commit(None, text) {
                self.shift_over(range.start, range.len(), text.len());
                self.bump(true, cx);
            }
        }
        self.after_typed(one, cx);
    }

    /// After a character typed: the completion list asked for, or narrowed to what's typed.
    fn after_typed(&mut self, ch: Option<char>, cx: &mut Context<Self>) {
        let Some(ch) = ch else {
            self.menu = None;
            return;
        };
        let word = ch.is_alphanumeric() || ch == '_' || ch == '$';
        let triggers = self
            .features
            .as_ref()
            .map(|f| f.trigger_characters())
            .unwrap_or_default();
        if self.menu.is_some() && word {
            self.filter_menu(cx);
        } else if triggers.contains(&ch) {
            self.ask_completions(Some(ch), cx);
        } else if word {
            // A word's first character asks; the rest narrow what came.
            let text = self.buffer.text();
            let w = edit::word_at(&text, self.buffer.cursor());
            if w.len() == ch.len_utf8() {
                self.ask_completions(None, cx);
            }
        } else {
            self.menu = None;
        }
    }

    // Completion.

    fn ask_completions(&mut self, trigger: Option<char>, cx: &mut Context<Self>) {
        let Some(features) = self.features.clone() else {
            return;
        };
        let text = self.buffer.text();
        let at = self.buffer.cursor();
        let task = features.completions(&text, at, trigger, cx);
        self.menu_task = Some(cx.spawn(async move |this, cx| {
            let items = task.await;
            let _ = this.update(cx, |this, cx| {
                if items.is_empty() {
                    this.menu = None;
                } else {
                    let text = this.buffer.text();
                    let range = edit::word_at(&text, this.buffer.cursor());
                    let range = range.start..this.buffer.cursor().max(range.start);
                    this.menu = Some(Menu {
                        all: items,
                        range,
                        lit: 0,
                        shown: vec![],
                    });
                    this.filter_menu(cx);
                }
                cx.notify();
            });
        }));
    }

    fn filter_menu(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let cursor = self.buffer.cursor();
        let Some(menu) = &mut self.menu else {
            return;
        };
        let word = edit::word_at(&text, cursor);
        menu.range = word.start..cursor.max(word.start);
        let typed = &text[menu.range.clone()];
        let mut shown: Vec<CompletionItem> = menu
            .all
            .iter()
            .filter(|i| edit::fuzzy(&i.code, typed))
            .cloned()
            .collect();
        // Those that start with what's typed first, as Monaco ranks them.
        let lower = typed.to_lowercase();
        shown.sort_by_key(|i| !i.code.to_lowercase().starts_with(&lower));
        if shown.is_empty() {
            self.menu = None;
        } else {
            menu.lit = menu.lit.min(shown.len() - 1);
            menu.shown = shown;
        }
        cx.notify();
    }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        let Some(item) = menu.shown.get(ix) else {
            return;
        };
        let range = menu.range.clone();
        let at = range.start + item.insert.len();
        self.apply(
            edit::Edit {
                range,
                text: item.insert.clone(),
                selection: (at, at),
            },
            EditKind::Other,
            cx,
        );
        self.buffer.close_undo_group();
    }

    // Hover.

    fn hover_at(&mut self, offset: Option<usize>, at: Point<Pixels>, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let Some(offset) = offset else {
            if self.hover.is_some() || self.hover_task.is_some() {
                self.hover = None;
                self.hover_task = None;
                cx.notify();
            }
            return;
        };
        let word = edit::word_at(&text, offset);
        let diagnostics: Vec<Diagnostic> = self
            .diagnostics
            .iter()
            .filter(|d| d.range.start <= offset && offset <= d.range.end.max(d.range.start + 1))
            .cloned()
            .collect();
        let range = if word.is_empty() {
            diagnostics
                .first()
                .map(|d| d.range.clone())
                .unwrap_or(offset..offset)
        } else {
            word
        };
        if self.hover.as_ref().is_some_and(|h| h.range == range) {
            return;
        }
        self.hover = None;
        if range.is_empty() && diagnostics.is_empty() {
            self.hover_task = None;
            cx.notify();
            return;
        }
        let features = self.features.clone();
        self.hover_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            let task = this
                .update(cx, |_, cx| features.map(|f| f.hover(&text, offset, cx)))
                .ok()
                .flatten();
            let view = match task {
                Some(t) => t.await,
                None => None,
            };
            let _ = this.update(cx, |this, cx| {
                if view.is_some() || !diagnostics.is_empty() {
                    this.hover = Some(Hover {
                        range,
                        view,
                        diagnostics,
                        at,
                    });
                }
                cx.notify();
            });
        }));
    }

    // Find.

    fn open_find(&mut self, _: &OpenFind, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.buffer.selected_text();
        let seed = if !selected.is_empty() && !selected.contains('\n') {
            Some(selected)
        } else {
            None
        };
        if self.find.is_none() {
            let input = cx.new(|cx| {
                TextInput::new(window, cx)
                    .with_style(InputStyle {
                        height: Some(px(24.)),
                        width: Some(px(180.)),
                        font_size: px(12.5),
                        ..InputStyle::field()
                    })
                    .with_placeholder("Find")
                    .with_keys(Keys {
                        escape: crate::EnterKey::Emit,
                        ..Keys::field()
                    })
            });
            cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
                InputEvent::Changed => this.refind(cx),
                InputEvent::Escape => this.close_find(cx),
                // Enter: the next match; Shift+Enter the one before.
                InputEvent::Submit(crate::Submit::ShiftEnter) => this.step_find(true, cx),
                InputEvent::Submit(_) => this.step_find(false, cx),
                _ => {}
            })
            .detach();
            self.find = Some(Find {
                input,
                matches: vec![],
                current: None,
            });
        }
        if let Some(f) = &self.find {
            let input = f.input.clone();
            if let Some(s) = seed {
                input.update(cx, |i, cx| i.set_text(&s, cx));
            }
            input.update(cx, |i, cx| {
                let n = i.text().len();
                i.select(Selection::new(0, n), cx);
                i.focus(window, cx);
            });
        }
        self.refind(cx);
    }

    fn refind(&mut self, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let cursor = self.buffer.selection().range().start;
        if let Some(f) = &mut self.find {
            let q = f.input.read(cx).text();
            f.matches = edit::find_all(&text, &q);
            f.current = f
                .matches
                .iter()
                .position(|m| m.start >= cursor)
                .or(if f.matches.is_empty() { None } else { Some(0) });
        }
        self.show_current(cx);
    }

    fn show_current(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = &self.find
            && let Some(m) = f.current.and_then(|c| f.matches.get(c)).cloned()
        {
            self.buffer.select(Selection::new(m.start, m.end));
            self.autoscroll = true;
        }
        cx.notify();
    }

    fn step_find(&mut self, back: bool, cx: &mut Context<Self>) {
        if let Some(f) = &mut self.find {
            let n = f.matches.len();
            if n == 0 {
                return;
            }
            f.current = Some(match f.current {
                None => 0,
                Some(c) if back => (c + n - 1) % n,
                Some(c) => (c + 1) % n,
            });
        }
        self.show_current(cx);
    }

    fn close_find(&mut self, cx: &mut Context<Self>) {
        self.find = None;
        cx.notify();
    }

    // Motions, by rows of the last layout.

    fn row_motion(&mut self, down: bool) -> usize {
        let cursor = self.buffer.cursor();
        let line = self.buffer.line_of(cursor);
        let Some(layout) = &self.layout else {
            return cursor;
        };
        let x = self
            .goal_x
            .unwrap_or_else(|| layout.x_for(&self.buffer, cursor));
        self.goal_x = Some(x);
        let target = if down {
            if line + 1 >= self.buffer.line_count() {
                return self.buffer.len();
            }
            line + 1
        } else {
            if line == 0 {
                return 0;
            }
            line - 1
        };
        layout.offset_in_line(&self.buffer, target, x)
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.buffer.move_to(offset);
        self.moved(cx);
    }
    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.buffer.select_to(offset);
        self.moved(cx);
    }
    fn move_vertically(&mut self, offset: usize, select: bool, cx: &mut Context<Self>) {
        let goal = self.goal_x;
        if select {
            self.select_to(offset, cx);
        } else {
            self.move_to(offset, cx);
        }
        self.goal_x = goal;
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.buffer.selection();
        let to = if sel.is_empty() {
            self.buffer.prev_grapheme(sel.head)
        } else {
            sel.range().start
        };
        self.move_to(to, cx);
    }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.buffer.selection();
        let to = if sel.is_empty() {
            self.buffer.next_grapheme(sel.head)
        } else {
            sel.range().end
        };
        self.move_to(to, cx);
    }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            let n = menu.shown.len();
            menu.lit = (menu.lit + n - 1) % n;
            self.menu_scroll.scroll_to_item(menu.lit);
            cx.notify();
            return;
        }
        let to = self.row_motion(false);
        self.move_vertically(to, false, cx);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            menu.lit = (menu.lit + 1) % menu.shown.len();
            self.menu_scroll.scroll_to_item(menu.lit);
            cx.notify();
            return;
        }
        let to = self.row_motion(true);
        self.move_vertically(to, false, cx);
    }
    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.prev_grapheme(self.buffer.cursor());
        self.select_to(to, cx);
    }
    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.next_grapheme(self.buffer.cursor());
        self.select_to(to, cx);
    }
    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.row_motion(false);
        self.move_vertically(to, true, cx);
    }
    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.row_motion(true);
        self.move_vertically(to, true, cx);
    }
    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.word_start(self.buffer.cursor());
        self.move_to(to, cx);
    }
    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.word_end(self.buffer.cursor());
        self.move_to(to, cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.word_start(self.buffer.cursor());
        self.select_to(to, cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.word_end(self.buffer.cursor());
        self.select_to(to, cx);
    }
    fn smart_home(&mut self, _: &SmartHome, _: &mut Window, cx: &mut Context<Self>) {
        let to = edit::smart_home(&self.buffer.text(), self.buffer.cursor());
        self.move_to(to, cx);
    }
    fn select_smart_home(&mut self, _: &SelectSmartHome, _: &mut Window, cx: &mut Context<Self>) {
        let to = edit::smart_home(&self.buffer.text(), self.buffer.cursor());
        self.select_to(to, cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.line_range(self.buffer.cursor()).start;
        self.move_to(to, cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.line_range(self.buffer.cursor()).end;
        self.move_to(to, cx);
    }
    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.line_range(self.buffer.cursor()).start;
        self.select_to(to, cx);
    }
    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.line_range(self.buffer.cursor()).end;
        self.select_to(to, cx);
    }
    fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }
    fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.buffer.len(), cx);
    }
    fn select_doc_start(&mut self, _: &SelectDocStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, cx);
    }
    fn select_doc_end(&mut self, _: &SelectDocEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.buffer.len(), cx);
    }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_all();
        self.moved(cx);
    }

    // Edits.

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.buffer.selection();
        if sel.is_empty()
            && let Some(r) = edit::backspace_pair(&self.buffer.text(), sel.head, &self.over)
        {
            let at = r.start;
            self.apply(
                edit::Edit {
                    range: r,
                    text: String::new(),
                    selection: (at, at),
                },
                EditKind::DeleteBackward,
                cx,
            );
        } else {
            self.edit_with(Buffer::delete_backward, cx);
        }
        if self.menu.is_some() {
            self.filter_menu(cx);
        }
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.edit_with(Buffer::delete_forward, cx);
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.word_start(self.buffer.cursor());
        self.edit_with(|b| b.delete_to(to), cx);
    }
    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.buffer.word_end(self.buffer.cursor());
        self.edit_with(|b| b.delete_to(to), cx);
    }
    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = self.buffer.line_range(self.buffer.cursor()).start;
        self.edit_with(|b| b.delete_to(to), cx);
    }
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.over.clear();
        self.edit_with(Buffer::undo, cx);
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.over.clear();
        self.edit_with(Buffer::redo, cx);
    }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.buffer.selection();
        // With nothing selected, Monaco copies the line.
        let text = if sel.is_empty() {
            let r = self.buffer.line_range(sel.head);
            format!("{}\n", self.buffer.slice(r))
        } else {
            self.buffer.selected_text()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let sel = self.buffer.selection();
        let range = if sel.is_empty() {
            let r = self.buffer.line_range(sel.head);
            r.start..(r.end + 1).min(self.buffer.len())
        } else {
            sel.range()
        };
        let text = self.buffer.slice(range.clone());
        cx.write_to_clipboard(ClipboardItem::new_string(
            if sel.is_empty() && !text.ends_with('\n') {
                format!("{text}\n")
            } else {
                text
            },
        ));
        self.edit_with(|b| b.replace_range(range, "").is_some(), cx);
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }
    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.buffer.selection().range();
        self.edit_with(|b| b.replace_range(range, text).is_some(), cx);
        self.buffer.close_undo_group();
    }
    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = &self.menu {
            let lit = m.lit;
            self.pick(lit, cx);
            return;
        }
        if !self.editable() {
            return;
        }
        let sel = self.buffer.selection();
        let e = edit::enter(
            &self.buffer.text(),
            (sel.anchor, sel.head),
            &self.lang,
            self.indent,
        );
        self.apply(e, EditKind::Other, cx);
    }
    fn shift_enter(&mut self, _: &ShiftEnter, w: &mut Window, cx: &mut Context<Self>) {
        self.enter(&Enter, w, cx);
    }
    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() || self.hover.take().is_some() {
            cx.notify();
        } else if self.find.is_some() {
            self.close_find(cx);
        } else {
            cx.propagate();
        }
    }
    fn indent_action(&mut self, _: &IndentLines, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = &self.menu {
            let lit = m.lit;
            self.pick(lit, cx);
            return;
        }
        if !self.editable() {
            cx.propagate();
            return;
        }
        let sel = self.buffer.selection();
        if let Some(e) = edit::tab(
            &self.buffer.text(),
            (sel.anchor, sel.head),
            self.indent,
            false,
        ) {
            self.apply(e, EditKind::Other, cx);
        }
    }
    fn outdent(&mut self, _: &OutdentLines, _: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() {
            cx.propagate();
            return;
        }
        let sel = self.buffer.selection();
        if let Some(e) = edit::tab(
            &self.buffer.text(),
            (sel.anchor, sel.head),
            self.indent,
            true,
        ) {
            self.apply(e, EditKind::Other, cx);
        }
    }
    fn toggle_comment(&mut self, _: &ToggleComment, _: &mut Window, cx: &mut Context<Self>) {
        let Some(prefix) = edit::line_comment(&self.lang) else {
            return;
        };
        let sel = self.buffer.selection();
        if let Some(e) = edit::toggle_comment(&self.buffer.text(), (sel.anchor, sel.head), prefix) {
            self.apply(e, EditKind::Other, cx);
        }
    }
    fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.step_find(false, cx);
        }
    }
    fn find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_some() {
            self.step_find(true, cx);
        }
    }
    fn show_completions(&mut self, _: &ShowCompletions, _: &mut Window, cx: &mut Context<Self>) {
        self.ask_completions(None, cx);
    }
    fn go_to_definition(
        &mut self,
        _: &GoToDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.buffer.cursor();
        self.definition_at(at, window, cx);
    }
    fn definition_at(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(f) = self.features.clone() {
            let text = self.buffer.text();
            f.definition(&text, at, window, cx);
        }
    }

    // The mouse.

    fn offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        Some(layout.offset_for(&self.buffer, position))
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.menu = None;
        self.hover = None;
        let Some(at) = self.offset_at(event.position) else {
            return;
        };
        if event.modifiers.secondary(cx) && event.click_count == 1 {
            self.buffer.move_to(at);
            self.moved(cx);
            self.definition_at(at, window, cx);
            return;
        }
        match event.click_count {
            2 => {
                let word = self.buffer.word_range(at);
                self.buffer.select(Selection::new(word.start, word.end));
                self.drag = Some(Drag::Words(word));
            }
            n if n >= 3 => {
                let line = self.buffer.line_range(at);
                let end = (line.end + 1).min(self.buffer.len());
                self.buffer.select(Selection::new(line.start, end));
                self.drag = Some(Drag::Lines(line.start..end));
            }
            _ => {
                if event.modifiers.shift {
                    self.buffer.select_to(at);
                } else {
                    self.buffer.move_to(at);
                }
                self.drag = Some(Drag::Chars);
            }
        }
        self.moved(cx);
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.clone() else {
            let at = self
                .layout
                .as_ref()
                .and_then(|l| l.text_offset_at(&self.buffer, event.position));
            self.hover_at(at, event.position, cx);
            return;
        };
        if !event.dragging() {
            self.drag = None;
            return;
        }
        let Some(at) = self.offset_at(event.position) else {
            return;
        };
        let unit = |range: Range<usize>, around: Range<usize>| {
            if at < range.start {
                Selection::new(range.end, around.start)
            } else {
                Selection::new(range.start, around.end.max(range.end))
            }
        };
        let sel = match drag {
            Drag::Chars => Selection::new(self.buffer.selection().anchor, at),
            Drag::Words(word) => unit(word, self.buffer.word_range(at)),
            Drag::Lines(line) => unit(line, self.buffer.line_range(at)),
        };
        if sel != self.buffer.selection() {
            self.buffer.select(sel);
            self.moved(cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag = None;
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = &self.layout else {
            return;
        };
        let delta = event.delta.pixel_delta(layout.line_height);
        let most = layout.most_scroll();
        let before = self.scroll;
        self.scroll.y = (self.scroll.y - delta.y).clamp(px(0.), most.y);
        self.scroll.x = (self.scroll.x - delta.x).clamp(px(0.), most.x);
        self.hover = None;
        // At its end, the page scrolls on (`alwaysConsumeMouseWheel: false`).
        if self.scroll != before {
            cx.stop_propagation();
            cx.notify();
        }
    }

    // Drawing what floats over the text.

    fn render_find(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let f = self.find.as_ref()?;
        let count = if f.matches.is_empty() {
            "No results".to_string()
        } else {
            format!("{} of {}", f.current.map_or(0, |c| c + 1), f.matches.len())
        };
        let button = |id: &'static str,
                      label: &'static str,
                      cx: &mut Context<Self>,
                      f: fn(&mut Self, &mut Context<Self>)| {
            div()
                .id(id)
                .px(px(5.))
                .rounded(px(4.))
                .text_size(px(12.))
                .text_color(MenuColors::text())
                .cursor(CursorStyle::PointingHand)
                .hover(|s| s.bg(gpui::rgba(0xffffff14)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| f(this, cx)))
                .child(label)
        };
        Some(
            div()
                .absolute()
                .top(px(0.))
                .right(px(14.))
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(6.))
                .py(px(4.))
                .rounded_b(px(4.))
                .bg(self.style.widget)
                .border_1()
                .border_color(self.style.widget_border)
                .shadow(vec![BoxShadow {
                    color: gpui::black().opacity(0.36),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(4.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .font_family(SANS)
                .key_context("CodeFind")
                .on_action(cx.listener(Self::find_next))
                .on_action(cx.listener(Self::find_previous))
                .child(f.input.clone())
                .child(
                    div()
                        .min_w(px(64.))
                        .text_size(px(12.))
                        .text_color(MenuColors::text())
                        .child(count),
                )
                .child(button("find-prev", "↑", cx, |t, cx| {
                    t.step_find(true, cx)
                }))
                .child(button("find-next", "↓", cx, |t, cx| {
                    t.step_find(false, cx)
                }))
                .child(button("find-close", "✕", cx, |t, cx| t.close_find(cx))),
        )
    }

    fn render_hover(&self, window: &Window) -> Option<impl IntoElement + use<>> {
        let h = self.hover.as_ref()?;
        if h.view.is_none() && h.diagnostics.is_empty() {
            return None;
        }
        let layout = self.layout.as_ref()?;
        let start = layout.point_of(&self.buffer, h.range.start);
        let top = start.y;
        let room_above = top - px(8.);
        let above = room_above > px(140.)
            || room_above > window.viewport_size().height - top - layout.line_height;
        // At the word's start, over its line (under it where there's no room), as Monaco puts it.
        let _ = h.at;
        let anchor = if above {
            point(start.x, top)
        } else {
            point(start.x, top + layout.line_height)
        };
        let mut body = div()
            .id("code-hover")
            .occlude()
            .max_w(px(500.))
            .max_h(px(250.))
            .overflow_y_scroll()
            .rounded(px(3.))
            .border_1()
            .border_color(self.style.widget_border)
            .bg(self.style.widget)
            .text_color(self.style.text)
            .font_family(SANS)
            .text_size(px(13.))
            .shadow(vec![BoxShadow {
                color: gpui::black().opacity(0.36),
                offset: point(px(0.), px(2.)),
                blur_radius: px(4.),
                spread_radius: px(0.),
                inset: false,
            }]);
        for d in &h.diagnostics {
            let source = d
                .source
                .as_ref()
                .map(|s| format!(" {s}"))
                .unwrap_or_default();
            body = body.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .border_b_1()
                    .border_color(self.style.widget_border)
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_color(d.severity.color())
                                    .child(huntaway_a11y::text(d.message.clone())),
                            )
                            .when(!source.is_empty(), |el| {
                                el.child(div().text_color(colors::faint()).child(source))
                            }),
                    ),
            );
        }
        if let Some(v) = &h.view {
            body = body.child(div().px(px(8.)).py(px(4.)).child(v.clone()));
        }
        Some(
            deferred(
                anchored()
                    .position(anchor)
                    .anchor(if above {
                        gpui::Anchor::BottomLeft
                    } else {
                        gpui::Anchor::TopLeft
                    })
                    .snap_to_window_with_margin(px(8.))
                    .child(huntaway_a11y::A11yExt::a11y(
                        body,
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                            .attr("class", "monaco-hover"),
                    )),
            )
            .with_priority(20),
        )
    }

    fn render_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.as_ref()?;
        if !self.focus.is_focused(window) {
            return None;
        }
        let layout = self.layout.as_ref()?;
        let at = layout.point_of(&self.buffer, menu.range.start);
        let anchor = point(at.x, at.y + layout.line_height);
        let list = div()
            .id("code-completions")
            .occlude()
            .w(px(430.))
            .max_h(px(12. * 24. + 2.))
            .overflow_y_scroll()
            .track_scroll(&self.menu_scroll)
            .rounded(px(3.))
            .border_1()
            .border_color(self.style.widget_border)
            .bg(self.style.widget)
            .font_family(self.style.font_family.clone())
            .text_size(self.style.font_size)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .children(menu.shown.iter().enumerate().map(|(i, item)| {
                let lit = i == menu.lit;
                div()
                    .id(i)
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(8.))
                    .text_color(self.style.text)
                    .when(lit, |d| d.bg(self.style.selection_inactive))
                    .cursor(CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick(i, cx)))
                    .child(div().flex_1().min_w_0().truncate().child(item.code.clone()))
                    .when_some(item.detail.clone(), |d, detail| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(200.))
                                .truncate()
                                .font_family(SANS)
                                .text_size(px(12.))
                                .text_color(colors::muted())
                                .child(detail),
                        )
                    })
            }));
        Some(
            deferred(
                anchored()
                    .position(anchor)
                    .snap_to_window_with_margin(px(8.))
                    .child(list),
            )
            .with_priority(20),
        )
    }
}

impl gpui::EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.buffer.range_from_utf16(&range_utf16);
        actual_range.replace(self.buffer.range_to_utf16(&range));
        Some(self.buffer.slice(range))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let sel = self.buffer.selection();
        Some(UTF16Selection {
            range: self.buffer.range_to_utf16(&sel.range()),
            reversed: sel.reversed(),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.buffer.range_from_utf16(&range_utf16);
        self.buffer.select(Selection::new(range.start, range.end));
        self.moved(cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.buffer.len_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buffer.marked().map(|m| self.buffer.range_to_utf16(&m))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.unmark();
        cx.notify();
    }

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text(&text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable() {
            return;
        }
        // Typing (no range, nothing composed) goes through Monaco's rules; anything else is put in as it is.
        if range_utf16.is_none() && self.buffer.marked().is_none() && !text.contains('\n') {
            self.type_text(text, cx);
            return;
        }
        let range = range_utf16.map(|r| self.buffer.range_from_utf16(&r));
        let had_marked = self.buffer.marked().is_some();
        let before = self.buffer.text();
        if self.buffer.commit(range, text) || had_marked {
            let _ = before;
            self.over.clear();
            self.bump(true, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable() {
            return;
        }
        let range = range_utf16.map(|r| self.buffer.range_from_utf16(&r));
        self.buffer
            .compose(range, new_text, new_selected_range_utf16);
        self.over.clear();
        self.bump(true, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: gpui::Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.buffer.range_from_utf16(&range_utf16);
        let start = layout.point_of(&self.buffer, range.start);
        let end = layout.point_of(&self.buffer, range.end);
        let end_x = if end.y == start.y {
            end.x
        } else {
            start.x + px(1.)
        };
        Some(gpui::Bounds::from_corners(
            start,
            point(end_x.max(start.x), start.y + layout.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.offset_at(point)?;
        Some(self.buffer.to_utf16(at))
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.editable()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        self.focus_changed(focused, window, cx);
        let palette = colors::palette();
        if palette != self.palette {
            self.style.repaint(&self.palette, &palette);
            self.palette = palette;
        }
        let find = self.render_find(cx);
        let hover = self.render_hover(window);
        let menu = self.render_menu(window, cx);
        div()
            .id("code-editor")
            .key_context(CODE_CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::smart_home))
            .on_action(cx.listener(Self::select_smart_home))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::doc_start))
            .on_action(cx.listener(Self::doc_end))
            .on_action(cx.listener(Self::select_doc_start))
            .on_action(cx.listener(Self::select_doc_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::shift_enter))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::indent_action))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::toggle_comment))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::show_completions))
            .on_action(cx.listener(Self::go_to_definition))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                if !*hovered {
                    this.hover = None;
                    this.hover_task = None;
                }
                cx.notify();
            }))
            .on_scroll(cx.listener(Self::on_scroll))
            .relative()
            .size_full()
            .bg(self.style.background)
            .font_family(self.style.font_family.clone())
            .text_size(self.style.font_size)
            .line_height(self.style.line_height)
            .text_color(self.style.text)
            .child(CodeElement {
                editor: cx.entity(),
            })
            .children(find)
            .children(hover)
            .children(menu)
    }
}

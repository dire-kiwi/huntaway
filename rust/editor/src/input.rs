//! [`TextInput`]: a single-line field, or (made by [`TextArea::new`]) a multi-line one that grows with its text up to a
//! greatest height. Keys come in as actions (bound by [`crate::bind_keys`] in the `TextInput` key context), typed text
//! and the input method's composition through GPUI's [`EntityInputHandler`], which `gpui_web` feeds from its hidden
//! `<textarea>` in the browser. What a key does to the text is [`Buffer`]'s.

use std::ops::Range;
use std::time::Duration;

use gpui::{
    App, Bounds, BoxShadow, ClickEvent, ClipboardItem, Context, CursorStyle, EventEmitter,
    FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollEvent, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Task, UTF16Selection, Window, actions,
    anchored, deferred, div, point, prelude::FluentBuilder, px, svg,
};

use crate::buffer::{Buffer, Selection};
use crate::completion::{CompletionSource, Completions};
use crate::element::{Layout, TextElement};
use crate::style::{InputStyle, MONO, MenuColors};
use huntaway_a11y::{A11yExt as _, Node, Request, Role};

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        DeleteToLineStart,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectHome,
        SelectEnd,
        DocStart,
        DocEnd,
        SelectDocStart,
        SelectDocEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Enter,
        ShiftEnter,
        SecondaryEnter,
        AltEnter,
        Escape,
        Tab,
        ShiftTab,
        ShowCharacterPalette,
    ]
);

/// What indenting with Tab inserts in a code box (QuizCard.tsx's `INDENT`).
const INDENT: &str = "  ";

/// QuizCard.tsx's `indented`: Tab indents in a code box (the selected lines, or at the caret), Shift+Tab takes an indent
/// off the selected lines. The new text and selection (byte offsets), or `None` to leave the key be.
pub fn indented(
    text: &str,
    start: usize,
    end: usize,
    outdent: bool,
) -> Option<(String, usize, usize)> {
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    if !outdent && start == end {
        let at = start + INDENT.len();
        return Some((
            format!("{}{INDENT}{}", &text[..start], &text[end..]),
            at,
            at,
        ));
    }
    let block = &text[line_start..end];
    let lines: Vec<&str> = block.split('\n').collect();
    let changed: Vec<String> = lines
        .iter()
        .map(|l| {
            if outdent {
                if let Some(rest) = l.strip_prefix('\t') {
                    rest.to_string()
                } else {
                    let n = l.len() - l.trim_start_matches(' ').len();
                    l[n.min(2)..].to_string()
                }
            } else {
                format!("{INDENT}{l}")
            }
        })
        .collect();
    let first = changed.first().map_or(0, |c| c.len()) as isize
        - lines.first().map_or(0, |l| l.len()) as isize;
    let next = changed.join("\n");
    let new_start = (start as isize + first).max(line_start as isize) as usize;
    let new_end = (end as isize + next.len() as isize - block.len() as isize) as usize;
    Some((
        format!("{}{next}{}", &text[..line_start], &text[end..]),
        new_start,
        new_end,
    ))
}

/// What one of the Enter keys does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterKey {
    /// Breaks the line (a text area only; a field treats it as `Emit`).
    Newline,
    /// Tells the owner: [`InputEvent::Submit`].
    Emit,
    /// Lets the key go on to the views around the field (a dialog's Ctrl+Enter).
    Propagate,
}

/// The Enter key pressed, with its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submit {
    Enter,
    ShiftEnter,
    /// Ctrl+Enter, or Cmd+Enter on a Mac.
    SecondaryEnter,
    AltEnter,
}

/// What the owner of a field chooses for Enter, its modified forms and Escape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    pub enter: EnterKey,
    pub shift_enter: EnterKey,
    pub secondary_enter: EnterKey,
    pub alt_enter: EnterKey,
    /// Escape: `Emit` sends [`InputEvent::Escape`], `Propagate` lets it go on (a dialog closes). An open completion
    /// list takes it first either way.
    pub escape: EnterKey,
}

impl Keys {
    /// A field's: Enter submits, Ctrl+Enter and Escape go on to what's around it.
    pub fn field() -> Self {
        Self {
            enter: EnterKey::Emit,
            shift_enter: EnterKey::Emit,
            secondary_enter: EnterKey::Propagate,
            alt_enter: EnterKey::Propagate,
            escape: EnterKey::Propagate,
        }
    }

    /// A text area's: Enter breaks the line, Ctrl+Enter goes on (to submit the dialog).
    pub fn area() -> Self {
        Self {
            enter: EnterKey::Newline,
            shift_enter: EnterKey::Newline,
            secondary_enter: EnterKey::Propagate,
            alt_enter: EnterKey::Newline,
            escape: EnterKey::Propagate,
        }
    }

    /// The composer's: Enter sends, Shift+Enter breaks the line, Alt+Enter queues.
    pub fn composer() -> Self {
        Self {
            enter: EnterKey::Emit,
            shift_enter: EnterKey::Newline,
            secondary_enter: EnterKey::Emit,
            alt_enter: EnterKey::Emit,
            escape: EnterKey::Propagate,
        }
    }
}

/// What a field tells its owner (`cx.subscribe`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// The text changed (typed, deleted, pasted, undone, a completion picked).
    Changed,
    /// The selection or caret moved, without the text changing.
    SelectionChanged,
    Submit(Submit),
    Escape,
    Focused,
    Blurred,
}

/// How far a drag selects: by character, or by the word or line a double or triple click started on.
#[derive(Clone, Debug)]
enum Drag {
    Chars,
    Words(Range<usize>),
    Lines(Range<usize>),
}

/// The completion list while it's open.
struct Menu {
    completions: Completions,
    lit: usize,
    /// An item was arrowed to since the list opened.
    arrowed: bool,
}

/// A text field or text area. Make one with `cx.new(|cx| TextInput::new(window, cx))` or
/// [`TextArea::new`], then set it up with the `with_*` builders.
pub struct TextInput {
    focus: FocusHandle,
    buffer: Buffer,
    style: InputStyle,
    /// The palette `style`'s colours are of.
    palette: crate::style::colors::Palette,
    placeholder: SharedString,
    /// Its accessible name (`aria-label`), where nothing labels it.
    aria_label: SharedString,
    title: Option<SharedString>,
    keys: Keys,
    password: bool,
    disabled: bool,
    read_only: bool,
    soft_wrap: bool,
    /// Tab and Shift+Tab indent (a quiz card's code box) rather than move the focus.
    tab_indent: bool,
    completion: Option<CompletionSource>,
    menu: Option<Menu>,
    menu_scroll: ScrollHandle,
    /// The start of the completion Escape closed, which stays closed until the text changes.
    closed_at: Option<usize>,
    pub(crate) layout: Option<Layout>,
    /// Runs of the text drawn marked (the new task dialog's tokens).
    marks: Vec<Mark>,
    pub(crate) scroll: Point<Pixels>,
    autoscroll: bool,
    /// The x Up and Down keep to, from where they started.
    goal_x: Option<Pixels>,
    drag: Option<Drag>,
    caret_shown: bool,
    blink: Option<Task<()>>,
    /// Whether it had the keyboard when last told or drawn.
    was_focused: bool,
    /// Attributes its accessibility node has besides its text (`type="number"`, an `aria-label`).
    a11y_attrs: Vec<(SharedString, SharedString)>,
    /// Its text as it first had the keyboard, and whether that has changed since: what a dialog it's in would lose
    /// (ui/Modal.tsx's `initial` and `hasDraft`).
    first_text: Option<String>,
    /// The value an unedited field last followed ([`TextInput::follow_unedited`]).
    followed: Option<String>,
    draft: huntaway_a11y::drafts::Draft,
    _subscriptions: Vec<gpui::Subscription>,
}

/// A run of a field's text drawn marked: its own colour, on a background with a ring round it (`rounded-[3px]
/// bg-accent/20 text-[#c8c8ff] ring-1 ring-accent/30`). `class` is the React span's, for the page's mirror.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// Byte offsets in the text.
    pub range: Range<usize>,
    pub text: Option<Hsla>,
    pub background: Option<Hsla>,
    pub ring: Option<Hsla>,
    pub class: SharedString,
    /// Another attribute of its span (`data-mention`).
    pub attr: Option<(&'static str, SharedString)>,
}

/// A multi-line [`TextInput`]: Enter breaks the line, the text wraps, and the box grows with it from
/// [`InputStyle::min_lines`] to [`InputStyle::max_height`].
pub struct TextArea;

impl TextArea {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(window: &mut Window, cx: &mut Context<TextInput>) -> TextInput {
        let mut input = TextInput::new(window, cx);
        input.buffer = Buffer::new("", true);
        input.keys = Keys::area();
        input.style = InputStyle::textarea();
        input
    }
}

impl EventEmitter<InputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

const BLINK: Duration = Duration::from_millis(530);

/// How wide `code` is in the mono at 12px, unrounded.
fn code_width(window: &Window, code: &SharedString) -> Pixels {
    let run = gpui::TextRun {
        len: code.len(),
        font: gpui::font(MONO),
        color: gpui::Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(code.clone(), px(12.), &[run], None)
        .width
}

impl TextInput {
    /// A single-line field, in `ui/controls.tsx`'s `Input` style.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        // Focus is also checked as it renders (focus_changed): a field focused before its window's first frame
        // isn't told by these.
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, window, cx| {
                this.focus_changed(true, window, cx)
            }),
            cx.on_blur(&focus, window, |this, window, cx| {
                this.focus_changed(false, window, cx)
            }),
        ];
        Self {
            first_text: None,
            followed: None,
            draft: huntaway_a11y::drafts::Draft::new(&focus),
            focus,
            buffer: Buffer::new("", false),
            style: InputStyle::field(),
            palette: crate::style::colors::palette(),
            placeholder: SharedString::default(),
            aria_label: SharedString::default(),
            title: None,
            marks: Vec::new(),
            keys: Keys::field(),
            password: false,
            disabled: false,
            read_only: false,
            soft_wrap: true,
            tab_indent: false,
            completion: None,
            menu: None,
            menu_scroll: ScrollHandle::new(),
            closed_at: None,
            layout: None,
            scroll: Point::default(),
            autoscroll: true,
            goal_x: None,
            drag: None,
            caret_shown: true,
            blink: None,
            was_focused: false,
            a11y_attrs: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    // Set up.

    /// An attribute of its accessibility node, as the React element has it (`type="number"`, which also takes only a
    /// number's characters, `aria-label`).
    pub fn with_a11y_attr(
        mut self,
        name: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        let (name, value) = (name.into(), value.into());
        if name == "type" {
            self.buffer.set_number(value == "number");
        }
        self.a11y_attrs.push((name, value));
        self
    }

    pub fn with_text(mut self, text: &str) -> Self {
        self.buffer.set_text(text);
        self
    }
    pub fn with_placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }
    /// `aria-label`: its accessible name, where no label names it.
    pub fn with_aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = label.into();
        self
    }
    /// Its accessible name (`aria-label`), as the React field's: [`TextInput::with_aria_label`].
    pub fn with_name(self, name: impl Into<SharedString>) -> Self {
        self.with_aria_label(name)
    }
    /// Its accessible name (the React field's `aria-label`): [`TextInput::with_aria_label`].
    pub fn with_label(self, label: impl Into<SharedString>) -> Self {
        self.with_aria_label(label)
    }

    /// Its `title`.
    pub fn with_title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// An attribute of the page's field (`class`, `data-…`), for the accessibility mirror.
    pub fn with_attr(
        mut self,
        name: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        self.a11y_attrs.push((name.into(), value.into()));
        self
    }

    pub fn with_style(mut self, style: InputStyle) -> Self {
        self.style = style;
        self.palette = crate::style::colors::palette();
        self
    }
    pub fn with_keys(mut self, keys: Keys) -> Self {
        self.keys = keys;
        self
    }
    /// Shows the text as dots, and doesn't copy or cut it.
    pub fn with_password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }
    pub fn with_disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Selectable and copyable, not editable.
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
    /// The most UTF-16 code units typing or pasting may make the text (HTML's `maxlength`).
    pub fn with_max_len(mut self, max: Option<usize>) -> Self {
        self.buffer.set_max_len(max);
        self
    }
    /// Whether a text area's lines wrap at its width (else it scrolls sideways).
    pub fn with_soft_wrap(mut self, wrap: bool) -> Self {
        self.soft_wrap = wrap;
        self
    }
    /// Tab indents the selected lines (or puts two spaces at the caret) and Shift+Tab takes an indent off, as a quiz
    /// card's code box (QuizCard.tsx's `indented`).
    pub fn with_tab_indent(mut self, on: bool) -> Self {
        self.tab_indent = on;
        self
    }
    pub fn with_completions(mut self, source: CompletionSource) -> Self {
        self.completion = Some(source);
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
    pub fn style(&self) -> &InputStyle {
        &self.style
    }
    pub fn multiline(&self) -> bool {
        self.buffer.multiline()
    }
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }
    /// Whether it has the keyboard (a disabled field never has).
    pub fn is_focused(&self, window: &Window) -> bool {
        !self.disabled && self.focus.is_focused(window)
    }
    /// The completion list's items and lit item, while it's open.
    pub fn completions(&self) -> Option<(&Completions, usize)> {
        self.menu.as_ref().map(|m| (&m.completions, m.lit))
    }

    // Change.

    /// Replaces the text, as the owner sets it (undo starts again); the caret goes to the end. It's a change like a typed
    /// one ([`InputEvent::Changed`]): for a value that only shows what's saved, [`TextInput::follow`].
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.set_text(text);
        self.closed_at = None;
        self.changed(cx);
    }
    /// Shows `text`, the owner's value, if it doesn't already, as a controlled input takes its `value`: no
    /// [`InputEvent::Changed`], so an owner that keeps edits doesn't take it for one. A number's field stays as it's
    /// typed while that's the same number (`1.` on the way to `1.5`).
    pub fn follow(&mut self, text: &str, cx: &mut Context<Self>) {
        let now = self.text();
        if now == self.buffer.sanitize(text) {
            return;
        }
        if self.buffer.is_number()
            && let (Ok(a), Ok(b)) = (now.parse::<f64>(), text.parse::<f64>())
            && a == b
        {
            return;
        }
        self.buffer.set_text(text);
        // What's typed from here on is the draft.
        self.first_text = self.first_text.is_some().then(|| self.text());
        self.closed_at = None;
        self.goal_x = None;
        self.refresh_completions(cx);
        cx.notify();
    }
    /// Follows `value` until it's edited, and again once the edit is put back (`useDraft`), for a field whose text is the
    /// only draft there is. It's made showing `value`.
    pub fn follow_unedited(&mut self, value: &str, cx: &mut Context<Self>) {
        let value = self.buffer.sanitize(value).into_owned();
        if self.followed.as_ref() == Some(&value) {
            return;
        }
        if self.followed.as_ref().is_none_or(|f| *f == self.text()) {
            self.follow(&value, cx);
        }
        self.followed = Some(value);
    }
    /// Replaces `range` with `text`, undoably (a completion the owner applies itself).
    pub fn replace(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.buffer.replace_range(range, text).is_some() {
            self.changed(cx);
        }
    }
    pub fn select(&mut self, selection: Selection, cx: &mut Context<Self>) {
        self.buffer.select(selection);
        self.moved(cx);
    }
    /// What it shows while it's empty.
    pub fn placeholder(&self) -> &str {
        &self.placeholder
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let placeholder = placeholder.into();
        if placeholder != self.placeholder {
            self.placeholder = placeholder;
            cx.notify();
        }
    }
    pub fn set_aria_label(&mut self, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.aria_label = label.into();
        cx.notify();
    }
    /// Sets (or with None, takes away) an attribute of its mirror's (`aria-invalid`).
    pub fn set_a11y_attr(&mut self, name: &str, value: Option<&str>, cx: &mut Context<Self>) {
        let was = self.a11y_attrs.clone();
        self.a11y_attrs.retain(|(n, _)| n.as_ref() != name);
        if let Some(v) = value {
            self.a11y_attrs.push((
                SharedString::from(name.to_owned()),
                SharedString::from(v.to_owned()),
            ));
        }
        if was != self.a11y_attrs {
            cx.notify();
        }
    }
    pub fn set_style(&mut self, style: InputStyle, cx: &mut Context<Self>) {
        self.style = style;
        self.palette = crate::style::colors::palette();
        cx.notify();
    }
    pub fn set_keys(&mut self, keys: Keys) {
        self.keys = keys;
    }
    pub fn set_disabled(&mut self, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.disabled = disabled;
        if disabled && self.focus.is_focused(window) {
            window.blur(cx);
        }
        cx.notify();
    }
    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        self.read_only = read_only;
        cx.notify();
    }
    pub fn set_completions(&mut self, source: Option<CompletionSource>, cx: &mut Context<Self>) {
        self.completion = source;
        self.refresh_completions(cx);
    }
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        if !self.disabled {
            window.focus(&self.focus, cx);
        }
    }

    // For the element.

    pub(crate) fn focus_handle_ref(&self) -> &FocusHandle {
        &self.focus
    }
    pub(crate) fn soft_wraps(&self) -> bool {
        self.soft_wrap
    }
    pub(crate) fn scroll(&self) -> Point<Pixels> {
        self.scroll
    }
    pub(crate) fn wants_autoscroll(&self) -> bool {
        self.autoscroll
    }
    pub(crate) fn caret_shown(&self) -> bool {
        self.caret_shown
    }
    pub(crate) fn placeholder_text(&self) -> SharedString {
        self.placeholder.clone()
    }
    /// Draws `marks` over the text from now on (the owner gives them again as the text changes).
    pub fn set_marks(&mut self, marks: Vec<Mark>, cx: &mut Context<Self>) {
        if marks != self.marks {
            self.marks = marks;
            cx.notify();
        }
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// Where a run of the text was drawn (window pixels, one box a row it's on, as tall as the font), as last laid out.
    pub fn range_bounds(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        let Some(layout) = &self.layout else {
            return vec![];
        };
        let range = self.offset_to_display(range.start)..self.offset_to_display(range.end);
        let origin = layout.bounds.origin - layout.scroll;
        layout
            .selection_rects(range, self.style.font_size, false)
            .into_iter()
            .map(|r| r + origin)
            .collect()
    }

    pub(crate) fn display_marks(&self) -> Vec<Mark> {
        self.marks
            .iter()
            .map(|m| Mark {
                range: self.offset_to_display(m.range.start)..self.offset_to_display(m.range.end),
                ..m.clone()
            })
            .collect()
    }

    pub(crate) fn laid_out(&mut self, layout: Layout) {
        self.scroll = layout.scroll;
        self.autoscroll = false;
        self.layout = Some(layout);
    }

    /// A password field shows a dot for each char.
    const DOT: char = '•';

    pub(crate) fn display_text(&self) -> String {
        if self.password {
            Self::DOT.to_string().repeat(self.buffer.rope().len_chars())
        } else {
            self.buffer.text()
        }
    }
    fn offset_to_display(&self, offset: usize) -> usize {
        if self.password {
            self.buffer.rope().byte_to_char(offset) * Self::DOT.len_utf8()
        } else {
            offset
        }
    }
    fn display_to_offset(&self, offset: usize) -> usize {
        if self.password {
            let chars = (offset / Self::DOT.len_utf8()).min(self.buffer.rope().len_chars());
            self.buffer.rope().char_to_byte(chars)
        } else {
            self.buffer.clamp(offset)
        }
    }
    pub(crate) fn display_selection(&self) -> Range<usize> {
        let r = self.buffer.selection().range();
        self.offset_to_display(r.start)..self.offset_to_display(r.end)
    }
    pub(crate) fn display_cursor(&self) -> usize {
        self.offset_to_display(self.buffer.cursor())
    }
    pub(crate) fn display_marked(&self) -> Option<Range<usize>> {
        self.buffer
            .marked()
            .map(|m| self.offset_to_display(m.start)..self.offset_to_display(m.end))
    }

    fn focus_changed(&mut self, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        if focused == self.was_focused {
            return;
        }
        self.was_focused = focused;
        if focused {
            if self.disabled {
                window.blur(cx);
                return;
            }
            if self.first_text.is_none() {
                self.first_text = Some(self.text());
            }
            self.start_blinking(cx);
            self.refresh_completions(cx);
            cx.emit(InputEvent::Focused);
        } else {
            self.blink = None;
            self.menu = None;
            self.drag = None;
            self.buffer.unmark();
            cx.emit(InputEvent::Blurred);
        }
        cx.notify();
    }

    // What happens after a change.

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.closed_at = None;
        self.after_edit(cx);
        cx.emit(InputEvent::Changed);
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.autoscroll = true;
        self.goal_x = None;
        self.caret_shown = true;
        self.start_blinking(cx);
        self.refresh_completions(cx);
        cx.notify();
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.after_edit(cx);
        cx.emit(InputEvent::SelectionChanged);
    }

    /// Restarts the caret's blink: solid while typing, then on and off (or solid: [`crate::set_still_caret`]).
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

    /// Asks the owner what to offer at the caret.
    fn refresh_completions(&mut self, cx: &mut Context<Self>) {
        let Some(source) = &self.completion else {
            self.menu = None;
            return;
        };
        let sel = self.buffer.selection();
        let found = if sel.is_empty() && self.buffer.marked().is_none() {
            source(&self.buffer.text(), sel.head)
        } else {
            None
        };
        let found = found.filter(|c| !c.items.is_empty() && Some(c.range.start) != self.closed_at);
        self.menu = found.map(|completions| {
            // The same item stays lit while the caret moves within what's typed; a change of it lights the first.
            let lit = match &self.menu {
                Some(m)
                    if m.completions.range == completions.range
                        && m.completions.items == completions.items =>
                {
                    m.lit
                }
                _ => 0,
            };
            let arrowed = matches!(&self.menu, Some(m) if m.arrowed && m.completions.range == completions.range);
            Menu {
                completions,
                lit,
                arrowed,
            }
        });
        cx.notify();
    }

    fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        let Some(item) = menu.completions.items.get(ix) else {
            return;
        };
        let range = menu.completions.range.clone();
        let caret = menu.completions.caret.unwrap_or(item.insert.len());
        if self
            .buffer
            .replace_range(range.clone(), &item.insert)
            .is_some()
        {
            self.buffer.move_to(range.start + caret);
            self.buffer.close_undo_group();
            self.changed(cx);
        }
    }

    fn editable(&self) -> bool {
        !self.disabled && !self.read_only
    }

    // Motions. Visual ones (rows of a wrapped text area) use the last layout.

    fn display_layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }

    fn row_motion(&mut self, down: bool) -> usize {
        let cursor = self.buffer.cursor();
        let Some(layout) = self.display_layout() else {
            return if down { self.buffer.len() } else { 0 };
        };
        let at = self.offset_to_display(cursor);
        let row = layout.row_of(at);
        let x = self.goal_x.unwrap_or_else(|| layout.point_for(at).x);
        let target = if down {
            if row + 1 >= layout.rows.len() {
                return self.buffer.len();
            }
            layout.offset_in_row(row + 1, x)
        } else {
            if row == 0 {
                return 0;
            }
            layout.offset_in_row(row - 1, x)
        };
        let target = self.display_to_offset(target);
        self.goal_x = Some(x);
        target
    }

    fn row_edge(&self, end: bool) -> usize {
        let cursor = self.buffer.cursor();
        if !self.multiline() {
            return if end { self.buffer.len() } else { 0 };
        }
        let Some(layout) = self.display_layout() else {
            let line = self.buffer.line_range(cursor);
            return if end { line.end } else { line.start };
        };
        let row = layout.row_of(self.offset_to_display(cursor));
        let at = if end {
            layout.row_end(row)
        } else {
            layout.rows[row].start
        };
        self.display_to_offset(at)
    }

    fn word_left_of(&self, at: usize) -> usize {
        if self.password {
            0
        } else {
            self.buffer.word_start(at)
        }
    }
    fn word_right_of(&self, at: usize) -> usize {
        if self.password {
            self.buffer.len()
        } else {
            self.buffer.word_end(at)
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.buffer.move_to(offset);
        self.moved(cx);
    }
    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.buffer.select_to(offset);
        self.moved(cx);
    }
    /// Keeps the x Up and Down started from (moved() forgets it).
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
            let n = menu.completions.items.len();
            menu.lit = (menu.lit + n - 1) % n;
            menu.arrowed = true;
            self.menu_scroll.scroll_to_item(menu.lit);
            cx.notify();
            return;
        }
        let sel = self.buffer.selection();
        if !sel.is_empty() {
            self.buffer.move_to(sel.range().start);
        }
        let to = self.row_motion(false);
        self.move_vertically(to, false, cx);
    }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.menu {
            menu.lit = (menu.lit + 1) % menu.completions.items.len();
            menu.arrowed = true;
            self.menu_scroll.scroll_to_item(menu.lit);
            cx.notify();
            return;
        }
        let sel = self.buffer.selection();
        if !sel.is_empty() {
            self.buffer.move_to(sel.range().end);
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
        let to = self.word_left_of(self.buffer.cursor());
        self.move_to(to, cx);
    }
    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.word_right_of(self.buffer.cursor());
        self.move_to(to, cx);
    }
    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.word_left_of(self.buffer.cursor());
        self.select_to(to, cx);
    }
    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.word_right_of(self.buffer.cursor());
        self.select_to(to, cx);
    }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.row_edge(false);
        self.move_to(to, cx);
    }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.row_edge(true);
        self.move_to(to, cx);
    }
    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.row_edge(false);
        self.select_to(to, cx);
    }
    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.row_edge(true);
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

    fn edit(&mut self, f: impl FnOnce(&mut Buffer) -> bool, cx: &mut Context<Self>) {
        if self.editable() && f(&mut self.buffer) {
            self.changed(cx);
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(Buffer::delete_backward, cx);
    }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(Buffer::delete_forward, cx);
    }
    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.word_left_of(self.buffer.cursor());
        self.edit(|b| b.delete_to(to), cx);
    }
    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        let to = self.word_right_of(self.buffer.cursor());
        self.edit(|b| b.delete_to(to), cx);
    }
    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let to = self.row_edge(false);
        self.edit(|b| b.delete_to(to), cx);
    }
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(Buffer::undo, cx);
    }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.edit(Buffer::redo, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.buffer.selection();
        if !sel.is_empty() && !self.password {
            huntaway_a11y::clipboard::copy_text(cx, &self.buffer.selected_text());
        }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let sel = self.buffer.selection();
        if sel.is_empty() || self.password || !self.editable() {
            return;
        }
        huntaway_a11y::clipboard::copy_text(cx, &self.buffer.selected_text());
        self.edit(|b| b.replace_range(sel.range(), "").is_some(), cx);
    }
    /// Natively, reads the clipboard; on the web the key isn't bound (crate::bind_keys), so the browser's own paste
    /// event brings the text to [`EntityInputHandler::paste`].
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }
    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.buffer.selection().range();
        self.edit(|b| b.replace_range(range, text).is_some(), cx);
    }

    fn enter_key(&mut self, key: Submit, action: EnterKey, cx: &mut Context<Self>) {
        // An open completion list takes a plain Enter.
        if key == Submit::Enter
            && let Some(m) = &self.menu
            && !(m.completions.enter_breaks && !m.arrowed)
        {
            let lit = m.lit;
            self.pick(lit, cx);
            return;
        }
        match action {
            EnterKey::Newline if self.multiline() => {
                self.edit(|b| b.insert("\n"), cx);
            }
            EnterKey::Newline | EnterKey::Emit => cx.emit(InputEvent::Submit(key)),
            EnterKey::Propagate => cx.propagate(),
        }
    }
    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        self.enter_key(Submit::Enter, self.keys.enter, cx);
    }
    fn shift_enter(&mut self, _: &ShiftEnter, _: &mut Window, cx: &mut Context<Self>) {
        self.enter_key(Submit::ShiftEnter, self.keys.shift_enter, cx);
    }
    fn secondary_enter(&mut self, _: &SecondaryEnter, _: &mut Window, cx: &mut Context<Self>) {
        self.enter_key(Submit::SecondaryEnter, self.keys.secondary_enter, cx);
    }
    fn alt_enter(&mut self, _: &AltEnter, _: &mut Window, cx: &mut Context<Self>) {
        self.enter_key(Submit::AltEnter, self.keys.alt_enter, cx);
    }
    fn escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu.take() {
            self.closed_at = Some(menu.completions.range.start);
            cx.notify();
            return;
        }
        match self.keys.escape {
            EnterKey::Propagate => cx.propagate(),
            _ => cx.emit(InputEvent::Escape),
        }
    }
    fn tab(&mut self, _: &Tab, _: &mut Window, cx: &mut Context<Self>) {
        match &self.menu {
            Some(m) => {
                let lit = m.lit;
                self.pick(lit, cx);
            }
            None if self.tab_indent && self.editable() => self.indent_lines(false, cx),
            None => cx.propagate(),
        }
    }
    fn shift_tab(&mut self, _: &ShiftTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.tab_indent && self.editable() {
            self.indent_lines(true, cx);
        } else {
            cx.propagate();
        }
    }
    /// The new text in at once, as one undo step, with the selection where `indented` puts it.
    fn indent_lines(&mut self, outdent: bool, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let r = self.buffer.selection().range();
        let Some((next, start, end)) = indented(&text, r.start, r.end, outdent) else {
            return;
        };
        if next == text {
            return;
        }
        // Only what changed is replaced.
        let head = text
            .bytes()
            .zip(next.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let tail = text[head..]
            .bytes()
            .rev()
            .zip(next[head..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        self.buffer
            .replace_range(head..text.len() - tail, &next[head..next.len() - tail]);
        self.buffer.select(Selection::new(start, end));
        self.buffer.close_undo_group();
        self.changed(cx);
    }
    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    // The mouse.

    /// The offset under `position` (window coordinates).
    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let Some(layout) = &self.layout else {
            return self.buffer.len();
        };
        let p = position - layout.bounds.origin + layout.scroll;
        self.display_to_offset(layout.offset_for(p))
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus, cx);
        window.request_virtual_keyboard();
        let at = self.offset_at(event.position);
        match event.click_count {
            2 => {
                let word = if self.password {
                    0..self.buffer.len()
                } else {
                    self.buffer.word_range(at)
                };
                self.buffer.select(Selection::new(word.start, word.end));
                self.drag = Some(Drag::Words(word));
            }
            n if n >= 3 => {
                let line = self.buffer.line_range(at);
                self.buffer.select(Selection::new(line.start, line.end));
                self.drag = Some(Drag::Lines(line));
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
            return;
        };
        if !event.dragging() {
            self.drag = None;
            return;
        }
        let at = self.offset_at(event.position);
        // A drag after a double or triple click selects whole words or lines from the one it started on.
        let unit = |range: Range<usize>, around: Range<usize>| {
            if at < range.start {
                Selection::new(range.end, around.start)
            } else {
                Selection::new(range.start, around.end.max(range.end))
            }
        };
        let sel = match drag {
            Drag::Chars => {
                let anchor = self.buffer.selection().anchor;
                Selection::new(anchor, at)
            }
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
        let most_y = (layout.content.height - layout.bounds.size.height).max(px(0.));
        let most_x = (layout.content.width - layout.bounds.size.width).max(px(0.));
        let before = self.scroll;
        self.scroll.y = (self.scroll.y - delta.y).clamp(px(0.), most_y);
        if !self.soft_wrap || !self.multiline() {
            self.scroll.x = (self.scroll.x - delta.x).clamp(px(0.), most_x);
        }
        if self.scroll != before {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn render_menu(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.as_ref()?;
        let layout = self.layout.as_ref()?;
        if !self.focus.is_focused(window) {
            return None;
        }
        let start = self.offset_to_display(menu.completions.range.start);
        let at = point(
            layout.point_for(start).x,
            // Chrome's list lands on the whole pixel above.
            (if menu.completions.below_line {
                // caretRect's: the caret's box's top and a line's height.
                layout.caret_top(start, self.style.font_size) + self.style.line_height
            } else {
                layout.caret_bottom(start, self.style.font_size)
            } + px(2.))
            .floor(),
        );
        let mut anchor = layout.bounds.origin - layout.scroll + at;
        // A list under the caret's line goes over it where there's more room there and not enough under it
        // (RefCompletion.tsx's `RefMenu`): as tall as it can be there, from 80 to 280.
        let mut corner = gpui::Anchor::TopLeft;
        let mut max_h = px(280.);
        if menu.completions.below_line {
            let top = layout.bounds.origin.y - layout.scroll.y
                + layout.caret_top(start, self.style.font_size);
            let below = window.viewport_size().height - (anchor.y - px(2.)) - px(10.);
            let above = top - px(10.);
            let rows = menu.completions.items.len() as f32 * 26.75
                + if menu.completions.title.is_some() {
                    26.
                } else {
                    0.
                };
            let tall = px(rows + 10.);
            let up = tall > below && above > below;
            max_h = (if up { above } else { below }).min(px(280.)).max(px(80.));
            if up {
                corner = gpui::Anchor::BottomLeft;
                anchor.y = top - px(2.);
            }
        }
        let shadow = MenuColors::shadow();
        let list = div()
            .id("completions")
            .occlude()
            .w(menu.completions.width)
            .max_h(max_h)
            .overflow_y_scroll()
            .track_scroll(&self.menu_scroll)
            .rounded_lg()
            .border_1()
            .border_color(MenuColors::border())
            .bg(MenuColors::background())
            .p_1()
            .shadow(vec![
                BoxShadow {
                    color: shadow,
                    offset: point(px(0.), px(20.)),
                    // GPUI's blur radius is the Gaussian's sigma, half CSS's.
                    blur_radius: px(12.5),
                    spread_radius: px(-5.),
                    inset: false,
                },
                BoxShadow {
                    color: shadow,
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(5.),
                    spread_radius: px(-6.),
                    inset: false,
                },
            ])
            .font_family(self.style.font_family.clone())
            .line_height(gpui::relative(1.5))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                // Keeps the field focused, so picking doesn't close the list first.
                window.prevent_default();
                cx.stop_propagation();
            })
            .when_some(menu.completions.title.clone(), |d, title| {
                d.child(
                    div()
                        .px_2()
                        .pt_1()
                        .pb_1()
                        .text_size(px(10.5))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(MenuColors::faint())
                        .child(SharedString::from(title.to_uppercase())),
                )
            })
            .children(menu.completions.items.iter().enumerate().map(|(i, item)| {
                let lit = i == menu.lit;
                // Chromium's rows are 26.75 high (`py-1` round a line of 18.75), each edge on the nearest pixel: so
                // many whole-pixel rows of 27 would drift down the list.
                let edge = |k: usize| (k as f32 * 26.75 + 0.001).round();
                div()
                    .id(i)
                    .h(px(edge(i + 1) - edge(i)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .text_size(px(12.5))
                    .text_color(if lit {
                        MenuColors::lit_text()
                    } else {
                        MenuColors::text()
                    })
                    .when(lit, |d| d.bg(MenuColors::lit()))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                        if let Some(m) = &mut this.menu
                            && m.lit != i
                        {
                            m.lit = i;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick(i, cx)))
                    .when_some(item.title.clone(), |d, t| {
                        d.tooltip(huntaway_widgets::tooltip::text(t))
                    })
                    .when_some(item.icon.clone(), |d, (path, color)| {
                        d.child(
                            svg()
                                .path(path)
                                .size(px(12.))
                                .flex_shrink_0()
                                .text_color(color),
                        )
                    })
                    .child(
                        div()
                            .flex_shrink_0()
                            // As wide as Chromium makes it (its fraction kept), so the label after it starts where
                            // the React list's does: GPUI rounds a text's width up to a whole pixel.
                            .w(code_width(window, &item.code) + px(0.001))
                            .whitespace_nowrap()
                            .font_family(MONO)
                            .text_size(px(12.))
                            .text_color(MenuColors::code())
                            .child(huntaway_a11y::text(item.code.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(huntaway_a11y::text(item.label.clone())),
                    )
                    .when_some(item.detail.clone(), |d, detail| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(MenuColors::faint())
                                .child(huntaway_a11y::text(detail)),
                        )
                    })
                    .a11y(option_node(item, lit))
            }))
            .a11y(
                Node::new(Role::ListBox)
                    .name(menu.completions.name.clone().unwrap_or_default())
                    .key("completions"),
            );
        Some(
            deferred(
                anchored()
                    .position(anchor)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(list),
            )
            // Over a dialog (huntaway-widgets' Modal is drawn at 10): the new task dialog's description lists here.
            .with_priority(20),
        )
    }
}

/// A completion's option in the mirror (`role=option`): named and shown by its code, label and detail, as the
/// React rows' text is.
fn option_node(item: &crate::completion::CompletionItem, lit: bool) -> Node {
    let mut text = format!(
        "{}{}",
        item.code,
        if item.label.is_empty() { "" } else { " " }
    );
    text.push_str(&item.label);
    if let Some(d) = &item.detail {
        text.push(' ');
        text.push_str(d);
    }
    let node = Node::new(Role::Option).text(text).selected(lit);
    match &item.title {
        Some(t) => node.title(t.clone()),
        None => node,
    }
}

impl gpui::EntityInputHandler for TextInput {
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
        _ignore_disabled_input: bool,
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
        let range = range_utf16.map(|r| self.buffer.range_from_utf16(&r));
        let had_marked = self.buffer.marked().is_some();
        if self.buffer.commit(range, text) || had_marked {
            self.changed(cx);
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
        self.changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: gpui::Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<gpui::Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.buffer.range_from_utf16(&range_utf16);
        let _ = element_bounds;
        let origin = layout.bounds.origin - layout.scroll;
        let start = layout.point_for(self.offset_to_display(range.start));
        let mut end = layout.point_for(self.offset_to_display(range.end));
        if end.y != start.y {
            end = point(layout.content.width, start.y);
        }
        Some(gpui::Bounds::from_corners(
            origin + start,
            origin + point(end.x, start.y + layout.line_height),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, element_bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.offset_at(point);
        Some(self.buffer.to_utf16(at))
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.editable()
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.is_focused(window);
        self.focus_changed(focused, window, cx);
        self.draft
            .set(self.first_text.as_ref().is_some_and(|t| *t != self.text()));
        let palette = crate::style::colors::palette();
        if palette != self.palette {
            self.style.repaint(&self.palette, &palette);
            self.palette = palette;
        }
        let style = &self.style;
        let multiline = self.multiline();
        let border = if focused && style.focus_border.is_some() {
            style.focus_border
        } else if !self.buffer.is_empty() && style.filled_border.is_some() {
            style.filled_border
        } else {
            style.border
        };
        let width = if focused {
            style.focus_width.or(style.width)
        } else {
            style.width
        };
        let menu = self.render_menu(window, cx);
        let node = self.a11y_node(cx);
        div()
            .key_context("TextInput")
            .when(!self.disabled, |d| d.track_focus(&self.focus))
            .cursor(if self.disabled {
                CursorStyle::Arrow
            } else {
                CursorStyle::IBeam
            })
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
            .on_action(cx.listener(Self::secondary_enter))
            .on_action(cx.listener(Self::alt_enter))
            .on_action(cx.listener(Self::escape))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::shift_tab))
            .on_action(cx.listener(Self::show_character_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_scroll))
            .flex()
            .flex_none()
            .when(multiline, |d| d.flex_col())
            .when(!multiline, |d| d.items_center())
            .when_some(style.height, |d, h| d.h(h))
            .map(|d| match width {
                Some(w) => d.w(w),
                None => d.w_full(),
            })
            .rounded(style.radius)
            .when_some(border, |d, c| d.border_1().border_color(c))
            .when_some(style.background, |d, c| d.bg(c))
            .when(focused, |d| {
                d.when_some(style.ring, |d, (width, color)| {
                    d.shadow(vec![BoxShadow {
                        color,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: width,
                        inset: false,
                    }])
                })
            })
            .pt(style.padding.top)
            .pr(style.padding.right)
            .pb(style.padding.bottom)
            .pl(style.padding.left)
            .font_family(style.font_family.clone())
            .text_size(style.font_size)
            .line_height(style.line_height)
            .text_color(style.text)
            .when(self.disabled, |d| d.opacity(0.5))
            .child(TextElement { input: cx.entity() })
            .children(menu)
            .a11y(node)
    }
}

impl TextInput {
    /// What the accessibility mirror shows of it: a text field (or area) of its text, whose mirror's focus and typing
    /// come back here.
    fn a11y_node(&self, cx: &mut Context<Self>) -> Node {
        let this = cx.entity().downgrade();
        let mut node = Node::new(if self.multiline() {
            Role::TextArea
        } else {
            Role::TextBox
        })
        .value(self.buffer.text())
        .selection({
            let r = self.buffer.selection().range();
            self.buffer.range_to_utf16(&r)
        })
        .password(self.password)
        .disabled(self.disabled)
        .focus(&self.focus)
        .handler(move |request, window, cx| {
            let _ = this.update(cx, |input, cx| match request {
                Request::Focus => input.focus(window, cx),
                Request::Select { .. } | Request::Scroll { .. } => {}
                Request::SetValue { text, selection } => {
                    if input.editable() {
                        // Filled in from the page before the focus it asked for has been told.
                        if input.first_text.is_none() {
                            input.first_text = Some(input.text());
                        }
                        if input.buffer.text() != *text {
                            input.set_text(text, cx);
                        }
                        let anchor = input.buffer.from_utf16(selection.start);
                        let head = input.buffer.from_utf16(selection.end);
                        input.select(Selection { anchor, head }, cx);
                    }
                }
                Request::File { .. } => {}
            });
        });
        if !self.placeholder.is_empty() {
            node = node.placeholder(self.placeholder.clone());
        }
        if !self.aria_label.is_empty() {
            node = node.name(self.aria_label.clone());
        }
        // Its font, as a check reads it from the field (a code box's monospace).
        node = node.attr(
            "style",
            format!("font-family:\"{}\"", self.style.font_family),
        );
        for (k, v) in &self.a11y_attrs {
            node = node.attr(k.clone(), v.clone());
        }
        if let Some(t) = &self.title {
            node = node.title(t.clone());
        }
        node
    }
}

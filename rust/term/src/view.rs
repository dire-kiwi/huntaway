//! The terminal in GPUI: [`TerminalView`] keeps a [`Term`] and draws it as the React terminal's xterm.js does (its
//! font at 13px on 1.28, its theme, its cell size), fits it to its box (as the fit addon does, leaving the scrollbar's
//! room), and turns keys, the mouse, the wheel and pastes into what the program gets, as [`TerminalEvent::Input`].
//! A new size goes out as [`TerminalEvent::Resize`]. The owner writes the program's output with
//! [`TerminalView::write`].

use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle as Pointer, DispatchPhase, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId,
    IntoElement, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PaintQuad, Pixels, Point, Render, ScrollDelta, ScrollEvent, ShapedLine, SharedString, Style,
    Task, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, div, fill, outline, point,
    prelude::*, px, relative, size,
};

use huntaway_a11y::A11yExt as _;

use crate::colors::{self, Rgba};
use crate::input::{self, Action, Button, Key, Mods};
use crate::term::{MouseMode, Point as Cell, SelectKind, Term, flags};

/// The React terminal's font: the bundled JetBrains Mono (the Nerd Font build, which has the symbols xterm.js takes
/// from "Symbols Nerd Font Mono").
pub const FONT_FAMILY: &str = "JetBrainsMono Nerd Font";
pub const FONT_SIZE: f32 = 13.;
pub const LINE_HEIGHT: f32 = 1.28;
/// The bold face the terminal draws bold text in (`fontWeightBold: 650`; the bundled faces are 400 and 700).
static BOLD_FONT: &[u8] = include_bytes!("../assets/fonts/JetBrainsMonoNerdFont-Bold.ttf");

/// Loads the bold face of the terminal's font (the regular and italic come with huntaway-widgets and
/// huntaway-markdown).
pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    cx.text_system()
        .add_fonts(vec![std::borrow::Cow::Borrowed(BOLD_FONT)])
}

/// What the terminal tells its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    /// Bytes for the program: keys, pastes, mouse reports, the terminal's answers.
    Input(Vec<u8>),
    /// The terminal fitted itself to its box for the first time, or to a new size.
    Resize { cols: u16, rows: u16 },
    /// A link in it was clicked: its owner opens it (huntaway-ui's `open_url`, a new tab on the web with no opener).
    OpenLink(String),
}

/// A cell's size, as xterm.js measures it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Metrics {
    width: Pixels,
    height: Pixels,
}

/// What the mouse is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    None,
    /// Selecting, from a press of the left button.
    Selecting,
    /// Reported to the program: the button held, and the last cell reported.
    Reporting(Button, (usize, usize)),
}

pub struct TerminalView {
    term: Term,
    focus: FocusHandle,
    metrics: Option<Metrics>,
    /// The text's box on the window, as last painted.
    bounds: Option<Bounds<Pixels>>,
    drag: Drag,
    /// The first cell of a press (to tell a click on a link from a drag).
    pressed_at: Option<(usize, usize)>,
    /// The link under the pointer: its row, first and last columns, address.
    hover: Option<(usize, usize, usize, String)>,
    /// Its size has been told ([`TerminalEvent::Resize`]).
    told: bool,
    /// The wheel's part of a line not yet scrolled.
    wheel_partial: f32,
    /// The cursor shows (it blinks while focused).
    blink_on: bool,
    /// Whether the cursor blinks (off for screenshots).
    pub blink: bool,
    _blinker: Option<Task<()>>,
    /// The room on the right the fit leaves (the fit addon's for xterm.js's scrollbar).
    pub scrollbar: Pixels,
    /// The padding of the box it is in, which the fit addon counts in (its parent's width and height are
    /// `border-box`).
    pub padding: gpui::Size<Pixels>,
    pub font_family: SharedString,
    /// What the accessibility mirror's helper textarea (xterm.js's `.xterm-helper-textarea`) holds since the last key
    /// GPUI took: what is typed or filled in there is sent as the difference from it.
    helper: String,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |v, _, cx| v.focus_changed(true, cx))
            .detach();
        cx.on_blur(&focus, window, |v, _, cx| v.focus_changed(false, cx))
            .detach();
        Self {
            term: Term::new(80, 24),
            focus,
            metrics: None,
            bounds: None,
            drag: Drag::None,
            pressed_at: None,
            hover: None,
            told: false,
            wheel_partial: 0.,
            blink_on: true,
            blink: true,
            _blinker: None,
            scrollbar: px(14.),
            padding: gpui::Size::default(),
            font_family: FONT_FAMILY.into(),
            helper: String::new(),
        }
    }

    pub fn term(&self) -> &Term {
        &self.term
    }

    /// The size it last fitted to.
    pub fn size(&self) -> (u16, u16) {
        (self.term.cols() as u16, self.term.rows() as u16)
    }

    /// Whether it has fitted itself to its box yet (and told its size).
    pub fn fitted(&self) -> bool {
        self.told
    }

    /// The program's output.
    pub fn write(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.term.advance(bytes);
        let replies = self.term.take_replies();
        if !replies.is_empty() {
            cx.emit(TerminalEvent::Input(replies));
        }
        // Copying in tmux (its mouse selection, copy mode) arrives as OSC 52.
        if let Some(text) = self.term.take_clipboard() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        self.blink_on = true;
        cx.notify();
    }

    /// Back to a blank terminal (before a reconnection, which repaints it).
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.term.reset();
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.term.modes.focus_events {
            cx.emit(TerminalEvent::Input(
                if focused { b"\x1b[I" } else { b"\x1b[O" }.to_vec(),
            ));
        }
        self.blink_on = true;
        self._blinker = (focused && self.blink).then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    if this
                        .update(cx, |v, cx| {
                            v.blink_on = !v.blink_on;
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            })
        });
        cx.notify();
    }

    /// Typed or pasted bytes: the view goes back to the screen, the selection goes.
    fn typed(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.term.scroll_to_bottom();
        self.term.clear_selection();
        self.blink_on = true;
        cx.emit(TerminalEvent::Input(bytes));
        cx.notify();
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = input::paste(text, self.term.modes.bracketed_paste);
        self.typed(bytes, cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.term.selection_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.term.clear_selection();
        cx.notify();
        true
    }

    /// The mirror's helper textarea now holds `text`: what was added to it is typed, what was taken off is
    /// backspaced (as xterm.js reads its own textarea's input).
    fn helper_value(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = if let Some(added) = text.strip_prefix(self.helper.as_str()) {
            added.as_bytes().to_vec()
        } else if let Some(gone) = self.helper.strip_prefix(text) {
            vec![0x7f; gone.chars().count()]
        } else {
            text.as_bytes().to_vec()
        };
        self.helper = text.to_owned();
        if !bytes.is_empty() {
            self.typed(bytes, cx);
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.helper.clear();
        let ks = &e.keystroke;
        let m = ks.modifiers;
        let mods = Mods {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.control,
            meta: m.platform,
        };
        let key = ks.key.as_str();
        // Ctrl+C copies when there is a selection, and is ^C otherwise (Ctrl+Shift+C copies too).
        if (m.control || m.platform) && key == "c" && self.copy(cx) {
            cx.stop_propagation();
            return;
        }
        let paste = ((m.control || m.platform) && key == "v") || (m.shift && key == "insert");
        if paste {
            // On the web the browser's paste event brings the text (EntityInputHandler::paste).
            if !cfg!(target_family = "wasm")
                && let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
            {
                self.paste_text(&text, cx);
                cx.stop_propagation();
            }
            return;
        }
        let mac = cx.platform_info().is_mac();
        match input::key(key, mods, self.term.modes.app_cursor, mac) {
            Key::Send(bytes) => {
                self.typed(bytes, cx);
                cx.stop_propagation();
            }
            Key::PageUp => {
                let rows = self.term.rows() as isize;
                self.term.scroll_display(rows - 1);
                cx.notify();
                cx.stop_propagation();
            }
            Key::PageDown => {
                let rows = self.term.rows() as isize;
                self.term.scroll_display(1 - rows);
                cx.notify();
                cx.stop_propagation();
            }
            Key::Ignore => {}
        }
    }

    /// The cell under `p` (on the window), clamped to the screen, and whether it is on it.
    fn cell_at(&self, p: Point<Pixels>) -> Option<(usize, usize)> {
        let (b, m) = (self.bounds?, self.metrics?);
        let x = ((p.x - b.origin.x) / m.width).floor().max(0.) as usize;
        let y = ((p.y - b.origin.y) / m.height).floor().max(0.) as usize;
        Some((x.min(self.term.cols() - 1), y.min(self.term.rows() - 1)))
    }

    /// The column boundary nearest `p`, for a selection of characters.
    fn boundary_at(&self, p: Point<Pixels>) -> Option<Cell> {
        let (b, m) = (self.bounds?, self.metrics?);
        let (_, y) = self.cell_at(p)?;
        let x = ((p.x - b.origin.x) / m.width).round().max(0.) as usize;
        let mut point = self.term.point_at(0, y);
        point.col = x.min(self.term.cols());
        Some(point)
    }

    fn reports_mouse(&self, mods: &gpui::Modifiers) -> bool {
        // Shift forces a selection, as xterm.js's `shouldForceSelection`.
        self.term.modes.mouse != MouseMode::Off && !mods.shift
    }

    fn report(
        &mut self,
        button: Button,
        action: Action,
        held: bool,
        at: (usize, usize),
        m: &gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let mods = Mods {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.control,
            meta: m.platform,
        };
        let modes = self.term.modes;
        if let Some(bytes) = input::mouse(
            modes.mouse,
            modes.mouse_encoding,
            button,
            action,
            held,
            at,
            mods,
        ) {
            cx.emit(TerminalEvent::Input(bytes));
        }
    }

    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let Some(at) = self.cell_at(e.position) else {
            return;
        };
        let button = match e.button {
            MouseButton::Left => Button::Left,
            MouseButton::Middle => Button::Middle,
            MouseButton::Right => Button::Right,
            _ => return,
        };
        self.pressed_at = Some(at);
        if self.reports_mouse(&e.modifiers) {
            self.term.clear_selection();
            self.report(button, Action::Down, true, at, &e.modifiers, cx);
            self.drag = Drag::Reporting(button, at);
            cx.notify();
            return;
        }
        match e.button {
            MouseButton::Left => {
                let kind = match e.click_count {
                    0 | 1 => SelectKind::Chars,
                    2 => SelectKind::Words,
                    _ => SelectKind::Lines,
                };
                let p = if kind == SelectKind::Chars {
                    self.boundary_at(e.position)
                } else {
                    Some(self.term.point_at(at.0, at.1))
                };
                if let Some(p) = p {
                    self.term.select_start(p, kind);
                }
                self.drag = Drag::Selecting;
            }
            // `rightClickSelectsWord`.
            MouseButton::Right => {
                let p = self.term.point_at(at.0, at.1);
                self.term.select_start(p, SelectKind::Words);
            }
            _ => {}
        }
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, hovered: bool, cx: &mut Context<Self>) {
        let at = self.cell_at(e.position);
        match self.drag {
            Drag::Selecting if e.pressed_button == Some(MouseButton::Left) => {
                if let Some(p) = self.boundary_at(e.position) {
                    let p = match self.term.selection.map(|s| s.kind) {
                        Some(SelectKind::Chars) | None => p,
                        Some(_) => {
                            let (x, y) = at.unwrap_or_default();
                            self.term.point_at(x, y)
                        }
                    };
                    self.term.select_to(p);
                    cx.notify();
                }
            }
            Drag::Reporting(button, last) => {
                if let Some(at) = at
                    && at != last
                {
                    self.report(button, Action::Move, true, at, &e.modifiers, cx);
                    self.drag = Drag::Reporting(button, at);
                }
            }
            _ => {
                if hovered
                    && let Some(at) = at
                    && self.term.modes.mouse == MouseMode::Motion
                {
                    self.report(Button::None, Action::Move, false, at, &e.modifiers, cx);
                }
            }
        }
        // The link under the pointer.
        let hover = at.filter(|_| hovered).and_then(|(x, y)| {
            input::links(&self.term.row_chars(y))
                .into_iter()
                .find(|(a, b, _)| x >= *a && x <= *b)
                .map(|(a, b, url)| (y, a, b, url))
        });
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        let at = self.cell_at(e.position);
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Reporting(button, last) => {
                self.report(
                    button,
                    Action::Up,
                    false,
                    at.unwrap_or(last),
                    &e.modifiers,
                    cx,
                );
            }
            Drag::Selecting | Drag::None => {}
        }
        // A click on a link (pressed and let go on it) opens it.
        if e.button == MouseButton::Left
            && at.is_some()
            && at == self.pressed_at
            && self.term.selection_range().is_none()
            && let Some((_, _, _, url)) = &self.hover
        {
            cx.emit(TerminalEvent::OpenLink(url.clone()));
        }
        self.pressed_at = None;
        cx.notify();
    }

    fn scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(m) = self.metrics else { return };
        let dy = match e.delta {
            ScrollDelta::Pixels(p) => f32::from(p.y) / f32::from(m.height),
            ScrollDelta::Lines(l) => l.y,
        };
        if e.modifiers.shift || dy == 0. {
            return;
        }
        // Lines up (positive dy is up in GPUI, as a page scrolled back).
        self.wheel_partial += dy;
        let lines = self.wheel_partial.trunc() as isize;
        self.wheel_partial = self.wheel_partial.fract();
        if lines == 0 {
            return;
        }
        let Some(at) = self.cell_at(e.position) else {
            return;
        };
        let button = if lines > 0 {
            Button::WheelUp
        } else {
            Button::WheelDown
        };
        if self.term.modes.mouse != MouseMode::Off {
            // One report a wheel event, as xterm.js sends.
            self.report(button, Action::Down, false, at, &e.modifiers, cx);
        } else if self.term.history() == 0 {
            // No history (the alternate screen: tmux, vim): the wheel is the arrow keys.
            let seq = format!(
                "\x1b{}{}",
                if self.term.modes.app_cursor { 'O' } else { '[' },
                if lines > 0 { 'A' } else { 'B' }
            );
            cx.emit(TerminalEvent::Input(
                seq.repeat(lines.unsigned_abs()).into_bytes(),
            ));
        } else {
            self.term.scroll_display(lines);
            cx.notify();
        }
    }

    /// Fits the terminal to `bounds`, telling the owner of a new size.
    fn fit(&mut self, bounds: Bounds<Pixels>, metrics: Metrics, cx: &mut Context<Self>) {
        self.metrics = Some(metrics);
        self.bounds = Some(bounds);
        let width = f32::from(bounds.size.width + self.padding.width - self.scrollbar);
        let height = f32::from(bounds.size.height + self.padding.height);
        if width <= 0. || height <= 0. {
            return;
        }
        let cols = ((width / f32::from(metrics.width)).floor() as usize).max(2);
        let rows = ((height / f32::from(metrics.height)).floor() as usize).max(1);
        // The first fit is told even when it keeps the size: the owner connects once it knows it.
        if !self.told || (cols, rows) != (self.term.cols(), self.term.rows()) {
            self.told = true;
            self.term.resize(cols, rows);
            cx.emit(TerminalEvent::Resize {
                cols: cols as u16,
                rows: rows as u16,
            });
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("terminal")
            .size_full()
            .track_focus(&self.focus)
            .key_context("Terminal")
            .on_key_down(cx.listener(Self::key_down))
            .child(TerminalElement { view: cx.entity() })
            // xterm.js's element, which the page's checks find by its class (the rows and the helper textarea are
            // recorded in the grid's prepaint).
            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).attr("class", "xterm"))
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<std::ops::Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn paste(&mut self, item: ClipboardItem, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text(&text, cx);
        }
    }

    /// Typed text.
    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !text.is_empty() {
            self.typed(text.as_bytes().to_vec(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        _: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    /// The cursor's cell, where an input method puts its window.
    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (b, m) = (self.bounds?, self.metrics?);
        let (x, y) = self.term.cursor();
        Some(Bounds::new(
            point(
                b.origin.x + m.width * x as f32,
                b.origin.y + m.height * y as f32,
            ),
            size(m.width, m.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The accessibility mirror's xterm.js parts: `.xterm-rows`, the screen's text, and `.xterm-helper-textarea` at the
/// cursor, a field whose typing goes to the program.
fn mirror(
    entity: &Entity<TerminalView>,
    view: &TerminalView,
    bounds: Bounds<Pixels>,
    cursor: (usize, usize),
    (cw, ch): (Pixels, Pixels),
    window: &Window,
) {
    use huntaway_a11y::{Node, Request, Role};
    let term = &view.term;
    let mut rows: Vec<String> = (0..term.rows())
        .map(|y| term.view_row(y).text(0, term.cols(), true))
        .collect();
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    huntaway_a11y::leaf(
        Node::new(Role::Generic)
            .attr("class", "xterm-rows")
            .text(rows.join("\n")),
        bounds,
        window,
    );
    let weak = entity.downgrade();
    let helper = Node::new(Role::TextArea)
        .attr("class", "xterm-helper-textarea")
        .name("Terminal input")
        .value(view.helper.clone())
        .focus(&view.focus)
        .handler(move |request, window, cx| {
            let _ = weak.update(cx, |v, cx| match request {
                Request::Focus => v.focus.focus(window, cx),
                Request::SetValue { text, .. } => v.helper_value(text, cx),
                Request::Select { .. } | Request::Scroll { .. } | Request::File { .. } => {}
            });
        });
    let at = point(
        bounds.origin.x + cw * cursor.0.min(term.cols().saturating_sub(1)) as f32,
        bounds.origin.y + ch * cursor.1 as f32,
    );
    huntaway_a11y::leaf(helper, Bounds::new(at, size(cw, ch)), window);
}

/// The grid: see the module.
struct TerminalElement {
    view: Entity<TerminalView>,
}

pub struct Prepainted {
    hitbox: Hitbox,
    background: Hsla,
    quads: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    /// Drawn over the text: the cursor's outline when unfocused.
    over: Vec<PaintQuad>,
    line_height: Pixels,
}

fn hsla(c: Rgba) -> Hsla {
    gpui::Rgba {
        r: c.r as f32 / 255.,
        g: c.g as f32 / 255.,
        b: c.b as f32 / 255.,
        a: c.a as f32 / 255.,
    }
    .into()
}

/// The cell size xterm.js works out (DomRenderer.ts `_updateDimensions`): the font's advance, and its ascent and
/// descent (whole CSS pixels each, as Chromium's `fontBoundingBox` gives them) rounded up to device pixels, times the
/// line height, rounded down.
fn metrics(family: &SharedString, window: &Window) -> Metrics {
    let ts = window.text_system();
    let font = gpui::font(family.clone());
    let id = ts.resolve_font(&font);
    let size = px(FONT_SIZE);
    let advance = ts
        .advance(id, size, 'W')
        .map_or(px(FONT_SIZE * 0.6), |s| s.width);
    let dpr = window.scale_factor();
    let ascent = f32::from(ts.ascent(id, size)).round();
    let descent = f32::from(-ts.descent(id, size)).round();
    let char_h = ((ascent + descent) * dpr).ceil();
    let cell_h = (char_h * LINE_HEIGHT).floor() / dpr;
    Metrics {
        width: advance,
        height: px(cell_h),
    }
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepainted;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(relative(1.).into(), relative(1.).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepainted {
        let family = self.view.read(cx).font_family.clone();
        let m = metrics(&family, window);
        self.view.update(cx, |v, cx| {
            v.term.flush_sync();
            v.fit(bounds, m, cx)
        });
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let view = self.view.read(cx);
        let focused = view.focus.is_focused(window);
        let term = &view.term;
        let palette = &term.palette;
        let selection = term.selection_range();
        let (cols, rows) = (term.cols(), term.rows());
        let (cw, ch) = (m.width, m.height);
        let origin = bounds.origin;
        let font_size = px(FONT_SIZE);
        // No ligatures: xterm.js's spans have a letter spacing, which turns them off in Chromium.
        let base_font = Font {
            features: gpui::FontFeatures::disable_ligatures(),
            ..gpui::font(family.clone())
        };
        let mut quads = vec![];
        let mut over = vec![];
        let mut lines = vec![];
        let cursor = term.cursor();
        let cursor_shown = term.modes.show_cursor && term.display_offset() == 0;
        let hover = view.hover.clone();
        for y in 0..rows {
            let row = term.view_row(y);
            let top = origin.y + ch * y as f32;
            // A run of cells drawn as one line: its first column, text and text runs.
            let mut run_start = 0usize;
            let mut text = String::new();
            let mut runs: Vec<TextRun> = vec![];
            let flush = |run_start: usize,
                         text: &mut String,
                         runs: &mut Vec<TextRun>,
                         lines: &mut Vec<(Point<Pixels>, ShapedLine)>,
                         window: &mut Window| {
                if text.trim_end().is_empty()
                    && runs
                        .iter()
                        .all(|r| r.underline.is_none() && r.strikethrough.is_none())
                {
                    text.clear();
                    runs.clear();
                    return;
                }
                let line = window.text_system().shape_line(
                    SharedString::from(std::mem::take(text)),
                    font_size,
                    &std::mem::take(runs),
                    Some(cw),
                );
                lines.push((point(origin.x + cw * run_start as f32, top), line));
            };
            let mut x = 0;
            while x < cols {
                let cell = &row.cells[x];
                if cell.pen.has(flags::SPACER) {
                    x += 1;
                    continue;
                }
                let wide = cell.pen.has(flags::WIDE);
                let span = if wide { 2 } else { 1 };
                let p = term.point_at(x, y);
                let selected = term.is_selected(selection, p);
                let (mut fg, bg) = palette.cell(&cell.pen, selected);
                let left = origin.x + cw * x as f32;
                let cell_bounds = Bounds::new(point(left, top), size(cw * span as f32, ch));
                if let Some(bg) = bg {
                    quads.push(fill(cell_bounds, hsla(bg)));
                }
                // The selection is drawn opaque (`selectionBackgroundOpaque`).
                if selected {
                    quads.push(fill(
                        cell_bounds,
                        hsla(colors::blend(palette.background(), colors::SELECTION)),
                    ));
                }
                let at_cursor = cursor_shown && (x, y) == cursor;
                if at_cursor {
                    if focused && (view.blink_on || !view.blink) {
                        quads.push(fill(cell_bounds, hsla(colors::CURSOR)));
                        fg = colors::CURSOR_ACCENT;
                    } else if !focused {
                        over.push(outline(
                            cell_bounds,
                            hsla(colors::CURSOR),
                            gpui::BorderStyle::Solid,
                        ));
                    }
                }
                let linked = hover
                    .as_ref()
                    .is_some_and(|(hy, a, b, _)| *hy == y && x >= *a && x <= *b);
                let underline =
                    (cell.pen.has(flags::UNDERLINE) || linked).then(|| UnderlineStyle {
                        thickness: px(1.),
                        color: Some(hsla(fg)),
                        wavy: false,
                    });
                let font = Font {
                    weight: if cell.pen.has(flags::BOLD) {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    style: if cell.pen.has(flags::ITALIC) {
                        FontStyle::Italic
                    } else {
                        FontStyle::Normal
                    },
                    ..base_font.clone()
                };
                let ch_text = if cell.pen.has(flags::HIDDEN) {
                    " ".to_owned()
                } else {
                    cell.text()
                };
                let run = TextRun {
                    len: ch_text.len(),
                    font,
                    color: hsla(fg),
                    background_color: None,
                    underline,
                    strikethrough: cell
                        .pen
                        .has(flags::STRIKE)
                        .then(|| gpui::StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(hsla(fg)),
                        }),
                };
                // A wide character, or one after one, starts a line of its own at its column.
                if wide || runs.is_empty() {
                    flush(run_start, &mut text, &mut runs, &mut lines, window);
                    run_start = x;
                }
                text.push_str(&ch_text);
                match runs.last_mut() {
                    Some(last)
                        if last.font == run.font
                            && last.color == run.color
                            && last.underline == run.underline
                            && last.strikethrough == run.strikethrough =>
                    {
                        last.len += run.len;
                    }
                    _ => runs.push(run),
                }
                if wide {
                    flush(run_start, &mut text, &mut runs, &mut lines, window);
                    run_start = x + 2;
                }
                x += span;
            }
            flush(run_start, &mut text, &mut runs, &mut lines, window);
        }
        if huntaway_a11y::enabled() {
            mirror(&self.view, view, bounds, cursor, (cw, ch), window);
        }
        if hover.is_some() {
            window.set_cursor_style(Pointer::PointingHand, &hitbox);
        } else {
            window.set_cursor_style(Pointer::IBeam, &hitbox);
        }
        Prepainted {
            hitbox,
            background: hsla(palette.background()),
            quads,
            lines,
            over,
            line_height: ch,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        p: &mut Prepainted,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        window.paint_quad(fill(bounds, p.background));
        for q in p.quads.drain(..) {
            window.paint_quad(q);
        }
        for (origin, line) in &p.lines {
            let _ = line.paint(*origin, p.line_height, TextAlign::Left, None, window, cx);
        }
        for q in p.over.drain(..) {
            window.paint_quad(q);
        }

        let view = self.view.clone();
        let hitbox = p.hitbox.clone();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                view.update(cx, |v, cx| v.mouse_down(e, window, cx));
                cx.stop_propagation();
            }
        });
        let view = self.view.clone();
        let hitbox = p.hitbox.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let hovered = hitbox.is_hovered(window);
                view.update(cx, |v, cx| v.mouse_move(e, hovered, cx));
            }
        });
        let view = self.view.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                view.update(cx, |v, cx| {
                    if v.drag != Drag::None || v.pressed_at.is_some() {
                        v.mouse_up(e, cx);
                    }
                });
            }
        });
        let view = self.view.clone();
        let hitbox = p.hitbox.clone();
        window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                view.update(cx, |v, cx| v.scroll(e, cx));
                cx.stop_propagation();
            }
        });
    }
}

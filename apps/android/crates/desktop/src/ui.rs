//! The board's parts, ported from apps/web/src/components/ui. Each returns an [`El`] the caller hangs its handler on.
//! A control's key is its automation id and must be the only one of its name on screen.

use std::cell::{Cell, RefCell};

use rune::tok::TextStyle;
use rune::{Align, Color, El, Icon, ScrollSpec, Side, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::{Kit, Loader, PaletteSeed};

use crate::icons;
use crate::state::State;
use crate::theme::{self, type_};

thread_local! {
    /// Something stands over what is being drawn.
    static COVERED: Cell<bool> = const { Cell::new(false) };
}

/// Says whether something stands over what is drawn from now on. Of two dialogs that keep every press, Rune may take the
/// lower for the one on top: only the last is one that does.
pub fn cover(covered: bool) {
    COVERED.set(covered);
}

pub fn covered() -> bool {
    COVERED.get()
}

/// A kit, and what it is of.
type KitOf = (theme::Look, std::rc::Rc<Kit>);

thread_local! {
    /// Rune's component kit in the board's colours, dark and light, once each is used.
    static KITS: RefCell<[Option<KitOf>; 2]> = const { RefCell::new([None, None]) };
}

/// Rune's kit, for its Markdown, menus and the like.
pub fn kit() -> std::rc::Rc<Kit> {
    KITS.with(|kits| {
        let now = theme::look();
        let own = &mut kits.borrow_mut()[usize::from(now.dark)];
        own.take_if(|(of, _)| *of != now);
        let seed = || PaletteSeed { bg: theme::bg(), fg: theme::fg(), accent: theme::accent() };
        own.get_or_insert_with(|| (now, std::rc::Rc::new(Kit::from_palette(seed())))).1.clone()
    })
}

pub fn icon(glyph: &'static Icon, size: f32, color: Color) -> El {
    rune::icon(glyph, size).color(color).a11y_hidden()
}

pub fn status_icon(status: huntaway_client::model::Status, size: f32) -> El {
    icon(crate::icons::status(status), size, theme::status(status))
}

pub fn spinner(size: f32, color: Color) -> El {
    Loader::new().size(size).color(color).essential(true).build(&kit())
}

pub fn dot(size: f32, color: Color) -> El {
    el().size(size, size).radius(size / 2.0).fill(color)
}

pub fn line() -> El {
    el().w_full().h(1.0).fill(theme::line())
}

/// Something to click: a button to assistive technology.
pub fn tap(key: impl Into<String>, label: impl Into<String>) -> El {
    row().key(key.into()).role("button").label(label).focusable(true).items_center()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Look {
    pub icon: Option<&'static Icon>,
    pub busy: bool,
    pub disabled: bool,
}

pub fn button(key: impl Into<String>, title: &str, kind: Kind, look: Look) -> El {
    let ink = match kind {
        Kind::Primary => Color::WHITE,
        Kind::Secondary => theme::fg(),
        Kind::Danger => theme::red(),
        Kind::Ghost => theme::muted(),
    };
    let (fill, line) = match kind {
        Kind::Primary => (theme::accent_strong(), theme::accent_strong()),
        Kind::Secondary => (theme::raised(), theme::line()),
        Kind::Danger => (theme::red().alpha(0.1), theme::red().alpha(0.3)),
        Kind::Ghost => (Color::TRANSPARENT, Color::TRANSPARENT),
    };
    let off = look.busy || look.disabled;
    let body = tap(key, title).center().gap(6.0).h(28.0).px(10.0).radius(6.0).fill(fill).border(1.0, line).hover(theme::hover()).disabled(off);
    let body = if off { body.opacity(0.5) } else { body };
    let mark = if look.busy { Some(spinner(13.0, ink)) } else { look.icon.map(|i| icon(i, 13.0, ink)) };
    body.children(mark).child(text(title.to_owned()).font(type_::BUTTON).color(ink).shrink().truncate())
}

/// A square button of one icon, which says what it does when the pointer rests on it.
pub fn icon_button(key: impl Into<String>, label: &str, glyph: &'static Icon, size: f32) -> El {
    tap(key, label).center().size(size, size).radius(6.0).hover(theme::hover()).help(label).child(icon(glyph, 14.0, theme::muted()))
}

/// A small box around a letter or a key.
pub fn tag(what: &str, ink: Color, fill: Color) -> El {
    row().center().px(6.0).h(18.0).radius(4.0).fill(fill).child(text(what.to_owned()).font(TextStyle::new(10.5, 500.0)).color(ink))
}

pub fn error_text(what: &str) -> El {
    text(what.to_owned()).role("alert").font(type_::SMALL).color(theme::red()).w_full().wrap().selectable(true)
}

/// Why something was refused, across the top of where it was asked for, until `close`.
pub fn error_bar(key: &str, why: &str, close: impl Fn(&mut State) + 'static) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .items_center()
        .gap(8.0)
        .px(16.0)
        .py(6.0)
        .fill(theme::red().alpha(0.1))
        .child(error_text(why).w(0.0).grow(1.0))
        .child(icon_button(format!("{key}/close"), "Dismiss", &icons::X, 24.0).on_press(close))
}

/// A text field over `edit`. Hang `.on_edit(|s: &mut State| &mut …)` on it.
pub fn input(key: impl Into<String>, label: &str, placeholder: &str, edit: &TextEdit) -> El {
    text_input(edit, type_::BODY)
        .key(key.into())
        .label(label)
        .placeholder(placeholder.to_owned(), theme::faint())
        .color(theme::fg())
        .caret(theme::fg(), theme::accent().alpha(0.4))
        .w_full()
        .min_h(32.0)
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .focus_border(theme::accent())
}

/// A vertical scroll viewport. Give it its share of the height: `.grow(1.0)` for a pane's body.
pub fn scroller(key: impl Into<String>) -> El {
    col().key(key.into()).w_full().min_h(0.0).scroll(ScrollSpec { stick_bottom: false })
}

/// A dialog over everything. Escape and a click beside it run `close`.
pub fn dialog(key: &str, title: &str, width: f32, body: Vec<El>, footer: El, close: fn(&mut State, &mut Tx)) -> El {
    let card = col()
        .key(key.to_owned())
        .role("dialog")
        .label(title)
        .w(width)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(12.0)
        .fill(theme::panel())
        .border(1.0, theme::line_strong())
        .shadow(16.0, 48.0, Color::BLACK.alpha(0.5))
        .child(text(title.to_owned()).role("heading").font(TextStyle::new(15.0, 600.0)).color(theme::fg()).w_full().wrap())
        .children(body)
        .child(footer);
    let card = if covered() { card } else { card.modal_tx(true, close) };
    over(format!("{key}/over")).center().padding(24.0).child(card)
}

/// The whole window, darkened, for what stands over it.
pub fn over(key: impl Into<String>) -> El {
    col().key(key.into()).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).fill(theme::scrim())
}

/// A small surface beside the element keyed `anchor`, `width` points wide.
pub fn popover(key: &str, anchor: &str, side: Side, align: Align, width: f32) -> El {
    col()
        .key(key.to_owned())
        .anchored(anchor, side, align, 6.0)
        .w(width)
        .padding(6.0)
        .gap(2.0)
        .radius(10.0)
        .fill(theme::panel())
        .border(1.0, theme::line_strong())
        .shadow(8.0, 28.0, Color::BLACK.alpha(0.4))
}

/// Prose in a dialog.
pub fn prose(what: impl Into<String>) -> El {
    text(what.into()).font(type_::BODY).color(theme::muted()).w_full().wrap()
}

/// A line of a list that is on or off.
pub fn check_line(key: impl Into<String>, label: &str, on: bool, lead: Option<El>) -> El {
    let mark = if on { Some(icon(&icons::CHECK, 12.0, theme::accent())) } else { None };
    tap(key, label)
        .role("checkbox")
        .a11y_selected(on)
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(6.0)
        .hover(theme::hover())
        .child(row().center().size(14.0, 14.0).children(mark))
        .children(lead)
        .child(text(label.to_owned()).font(type_::NAV).color(theme::fg()).w(0.0).grow(1.0).truncate())
}

/// Something of a form that is on or off, with its box.
pub fn check_box(key: impl Into<String>, label: &str, on: bool) -> El {
    tap(key, label)
        .role("checkbox")
        .a11y_selected(on)
        .gap(8.0)
        .child(check_mark(on))
        .child(text(label.to_owned()).font(type_::NAV).color(theme::fg()).shrink().wrap())
}

/// The box of something that is ticked or not.
pub fn check_mark(on: bool) -> El {
    let mark = on.then(|| icon(&icons::CHECK, 11.0, rune::Color::WHITE));
    let square = row().center().size(15.0, 15.0).radius(4.0).fill(if on { theme::accent() } else { theme::bg() });
    square.border(1.0, if on { theme::accent() } else { theme::line_strong() }).children(mark)
}

/// A small heading in a menu or a list.
pub fn group(what: &str) -> El {
    text(what.to_owned()).font(type_::HEADING).color(theme::faint()).px(8.0).pt(8.0).pb(4.0)
}

/// A control of the board's header: an icon, and words where there is room.
pub fn control(key: &str, title: &str, glyph: &'static Icon, words: Option<String>, on: bool) -> El {
    let ink = if on { theme::fg() } else { theme::muted() };
    tap(key, title)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .radius(6.0)
        .border(1.0, if on { theme::accent().alpha(0.4) } else { theme::line() })
        .fill(if on { theme::accent().alpha(0.08) } else { Color::TRANSPARENT })
        .hover(theme::hover())
        .help(title)
        .child(icon(glyph, 13.0, if on { theme::accent() } else { ink }))
        .children(words.map(|w| text(w).font(type_::BUTTON).color(ink)))
}

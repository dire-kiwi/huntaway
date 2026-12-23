//! The phone's parts, ported from apps/mobile/src/components/ui.tsx. Each returns an [`El`] the caller hangs its handler
//! on. A control's key is its automation id and must be the only one of its name on screen.

use rune::tok::{Family, TextStyle, motion};
use rune::{Align, Color, El, ScrollSpec, TextEdit, Tx, col, el, row, spacer, text, text_input};
use rune_kit::{Kit, PaletteSeed, Spinner};

use crate::icons::{self, Icon};
use crate::state::State;
use crate::theme::{self, radius, space, type_};

thread_local! {
    static KIT: Kit = Kit::from_palette(PaletteSeed { bg: theme::bg(), fg: theme::fg(), accent: theme::accent() });
}

/// Rune's component kit in Huntaway's colours, for its Markdown, Switch and the like.
pub fn with_kit<T>(f: impl FnOnce(&Kit) -> T) -> T {
    KIT.with(f)
}

pub fn icon(icon: Icon, size: f32, color: Color) -> El {
    text(icon.0.to_string()).font(TextStyle::new(size, 400.0).lh(size).family(Family::Named("Ionicons"))).color(color).a11y_hidden()
}

pub fn spinner(size: f32, color: Color) -> El {
    with_kit(|k| Spinner::new().size(size).color(color).build(k))
}

pub fn dot(color: Color) -> El {
    el().size(8.0, 8.0).radius(4.0).fill(color)
}

/// Something to tap: a button to assistive technology, dimmed while pressed.
pub fn tap(key: impl Into<String>, label: impl Into<String>) -> El {
    row().key(key.into()).role("button").label(label).focusable(true).items_center().press_brightness(1.25)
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
    pub icon: Option<Icon>,
    pub small: bool,
    pub busy: bool,
    pub disabled: bool,
}

pub fn button(key: impl Into<String>, title: &str, kind: Kind, look: Look) -> El {
    let ink = match kind {
        Kind::Danger => theme::red(),
        Kind::Ghost => theme::muted(),
        _ => theme::fg(),
    };
    let (fill, line) = match kind {
        Kind::Primary => (theme::accent_strong(), theme::accent_strong()),
        Kind::Secondary => (theme::raised(), theme::line()),
        Kind::Danger => (theme::red().alpha(0.1), theme::red().alpha(0.3)),
        Kind::Ghost => (Color::TRANSPARENT, Color::TRANSPARENT),
    };
    let off = look.busy || look.disabled;
    let (h, px, r) = if look.small { (36.0, space::MD, radius::SM) } else { (46.0, space::LG, radius::MD) };
    let body = tap(key, title).center().gap(6.0).h(h).px(px).radius(r).fill(fill).border(1.0, line).disabled(off);
    let body = if off { body.opacity(0.45) } else { body };
    if look.busy {
        return body.child(spinner(18.0, theme::fg()));
    }
    let style = if look.small { TextStyle { size: 14.0, ..type_::BUTTON } } else { type_::BUTTON };
    body.children(look.icon.map(|i| icon(i, if look.small { 15.0 } else { 17.0 }, ink))).child(text(title.to_owned()).font(style).color(ink))
}

pub fn icon_button(key: impl Into<String>, label: &str, glyph: Icon, color: Color) -> El {
    tap(key, label).center().size(44.0, 44.0).radius(radius::PILL).child(icon(glyph, 22.0, color))
}

pub fn chip(key: impl Into<String>, label: &str, selected: bool, glyph: Option<Icon>) -> El {
    let ink = if selected { theme::fg() } else { theme::muted() };
    tap(key, label)
        .a11y_selected(selected)
        .gap(6.0)
        .px(space::MD)
        .h(34.0)
        .radius(radius::PILL)
        .fill(if selected { theme::accent().alpha(0.16) } else { theme::panel() })
        .border(1.0, if selected { theme::accent() } else { theme::line() })
        .children(glyph.map(|g| icon(g, 14.0, ink)))
        .child(text(label.to_owned()).font(type_::MUTED).color(ink).max_w(200.0).truncate())
}

#[derive(Clone, Copy, Debug)]
pub enum Mark {
    Dot,
    Icon(Icon),
    Busy,
}

pub fn pill(label: &str, color: Color, mark: Mark) -> El {
    let mark = match mark {
        Mark::Dot => dot(color),
        Mark::Icon(i) => icon(i, 12.0, color),
        Mark::Busy => spinner(10.0, color),
    };
    row()
        .items_center()
        .gap(5.0)
        .px(8.0)
        .h(22.0)
        .radius(radius::PILL)
        .shrink()
        .fill(color.alpha(0.14))
        .child(mark)
        .child(text(label.to_owned()).font(type_::PILL).color(color).truncate())
}

pub fn card() -> El {
    col().mx(space::MD).my(4.0).padding(space::MD).gap(6.0).radius(radius::MD).fill(theme::panel()).border(1.0, theme::line())
}

pub fn empty(title: &str, hint: Option<&str>, glyph: Option<Icon>) -> El {
    col()
        .w_full()
        .padding(space::XL * 1.5)
        .gap(space::MD)
        .items_center()
        .children(glyph.map(|g| icon(g, 36.0, theme::line_strong())))
        .child(text(title.to_owned()).font(type_::TITLE).color(theme::muted()).max_w_full().wrap().align(Align::Center))
        .children(hint.map(|h| text(h.to_owned()).font(type_::MUTED).color(theme::faint()).max_w_full().wrap().align(Align::Center)))
}

pub fn error_text(what: &str) -> El {
    text(what.to_owned()).role("alert").font(type_::MUTED).color(theme::red()).w_full().wrap()
}

/// A list's heading; `open` draws its chevron. Hang `.on_press` on it to fold.
pub fn section(key: impl Into<String>, title: &str, color: Option<Color>, count: Option<usize>, open: Option<bool>) -> El {
    let body = tap(key, title)
        .w_full()
        .px(space::LG)
        .pt(space::LG)
        .pb(space::SM)
        .gap(space::SM)
        .children(color.map(dot))
        .child(text(title.to_owned()).font(type_::LABEL).color(theme::muted()))
        .children(count.map(|n| text(n.to_string()).font(type_::LABEL).color(theme::faint())))
        .child(spacer());
    match open {
        Some(open) => body.expanded(open).child(icon(if open { icons::CHEVRON_DOWN } else { icons::CHEVRON_FORWARD }, 14.0, theme::faint())),
        None => body.role("heading").focusable(false),
    }
}

/// A text field over `edit`. Hang `.on_edit(|s: &mut State| &mut …)` on it.
pub fn input(key: impl Into<String>, label: &str, placeholder: &str, edit: &TextEdit) -> El {
    text_input(edit, TextStyle::new(16.0, 400.0).lh(22.0))
        .key(key.into())
        .label(label)
        .placeholder(placeholder.to_owned(), theme::faint())
        .color(theme::fg())
        .w_full()
        .min_h(46.0)
        .px(space::MD)
        .py(12.0)
        .radius(radius::MD)
        .fill(theme::panel2())
        .border(1.0, theme::line())
        .focus_border(theme::accent())
}

/// A row of a [`sheet`].
pub fn sheet_row(key: impl Into<String>, label: &str, detail: Option<&str>, lead: Option<El>, selected: bool, danger: bool) -> El {
    let ink = if danger { theme::red() } else { theme::fg() };
    tap(key, label)
        .a11y_selected(selected)
        .w_full()
        .gap(space::MD)
        .min_h(48.0)
        .px(space::SM)
        .py(6.0)
        .radius(radius::SM)
        .press_fill(theme::raised())
        .children(lead)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(label.to_owned()).font(type_::BODY).color(ink).truncate())
                .children(detail.map(|d| text(d.to_owned()).font(type_::FAINT).color(theme::faint()).truncate())),
        )
        .children(selected.then(|| icon(icons::CHECKMARK, 18.0, theme::accent())))
}

/// A sheet over the screen's foot. `insets` are the window's bottom inset and height; closing it runs `close`.
pub fn sheet(title: &str, insets: (f32, f32), body: El, footer: Option<El>, close: fn(&mut State, &mut Tx)) -> El {
    let (bottom, height) = insets;
    let panel = col()
        .key("sheet")
        .role("dialog")
        .label(title)
        .w_full()
        .max_h(height * 0.88)
        .pt(space::SM)
        .pb(bottom.max(space::LG))
        .corners([radius::LG, radius::LG, 0.0, 0.0])
        .fill(theme::panel())
        .motion(motion::SNAPPY)
        .modal_tx(true, close)
        .child(el().self_center().size(36.0, 4.0).radius(2.0).fill(theme::line_strong()).mb(space::SM))
        .child(
            row()
                .w_full()
                .pl(space::LG)
                .pr(space::SM)
                .items_center()
                .justify_between()
                .child(text(title.to_owned()).role("heading").font(type_::SHEET_TITLE).color(theme::fg()).shrink().truncate())
                .child(icon_button("sheet/close", "Close", icons::CLOSE, theme::muted()).on_press(close)),
        )
        .child(col().key("sheet/scroll").w_full().shrink().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body.w_full().px(space::SM)))
        .children(footer.map(|f| el().w_full().px(space::LG).pt(space::MD).child(f)));
    col().key("sheet-back").absolute(0.0, 0.0).w_full().h_full().justify_end().fill(Color::srgb(0).alpha(0.55)).child(panel)
}

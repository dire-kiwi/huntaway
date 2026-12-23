//! The phone's parts, ported from apps/mobile/src/components/ui.tsx. Each returns an [`El`] the caller hangs its handler
//! on. A control's key is its automation id and must be the only one of its name on screen.

use rune::tok::{Family, TextStyle};
use rune::{Align, Color, Cx, Drag, Edge, El, GrowthSpec, Live, Phase, ScrollSpec, Spring, TextEdit, Transition, Tx, col, el, row, spacer, text, text_input};
use rune_kit::{Kit, Loader, PaletteSeed};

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
    with_kit(|k| Loader::new().size(size).color(color).essential(true).build(k))
}

pub fn dot(color: Color) -> El {
    el().size(8.0, 8.0).radius(4.0).fill(color)
}

/// Something to tap: a button to assistive technology, dimmed while pressed.
pub fn tap(key: impl Into<String>, label: impl Into<String>) -> El {
    row().key(key.into()).role("button").label(label).focusable(true).items_center().press_brightness(0.7)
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
    let body = row()
        .items_center()
        .gap(6.0)
        .px(space::MD)
        .h(34.0)
        .radius(radius::PILL)
        .fill(if selected { theme::accent().alpha(0.16) } else { theme::panel() })
        .border(1.0, if selected { theme::accent() } else { theme::line() })
        .children(glyph.map(|g| icon(g, 14.0, ink)))
        .child(text(label.to_owned()).font(type_::MUTED).color(ink).max_w(200.0).truncate());
    // A finger gets more than is drawn, without moving what is around it.
    tap(key, label).a11y_selected(selected).h(44.0).my(-5.0).child(body)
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
        .min_h(44.0)
        .press_brightness(1.0)
        .children(color.map(dot))
        .child(text(title.to_owned()).font(TextStyle { weight: 700.0, ..type_::LABEL }).color(theme::muted()).truncate())
        .children(count.map(|n| text(n.to_string()).font(TextStyle::new(13.0, 400.0)).color(theme::faint())))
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

/// An on/off switch. Hang `.on_press` on it to turn it over.
pub fn switch(key: impl Into<String>, label: &str, on: bool) -> El {
    let knob = el().size(20.0, 20.0).radius(10.0).fill(theme::fg()).absolute(if on { 23.0 } else { 3.0 }, 3.0).motion(GLIDE);
    let track = el().size(46.0, 26.0).radius(13.0).fill(if on { theme::accent_strong() } else { theme::line_strong() }).motion(GLIDE).child(knob);
    tap(key, label).role("switch").checked(on).h(44.0).child(track)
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

/// How screens and sheets move: quick, and without a bounce.
pub const GLIDE: Spring = Spring::new(0.32, 0.0);
/// How far up a sheet reaches, of the window's height.
const SHEET_MAX: f32 = 0.88;

thread_local! {
    /// How far down a finger has pulled the sheet.
    static PULL: Live<[f32; 2]> = Live::new([0.0, 0.0]);
}

/// The least and the most the UI follows the phone's text size: more would leave a narrow phone's rows no room.
pub const ZOOM: (f32, f32) = (0.85, 1.4);

/// Everything grows with the phone's text size, not only the text.
pub fn zoom(cx: &Cx<State>) -> f32 {
    cx.system_text_scale().clamp(ZOOM.0, ZOOM.1)
}

/// The system's bars at the window's edges: top, right, bottom, left. Rune gives them unzoomed.
pub fn safe_area(cx: &Cx<State>) -> [f32; 4] {
    cx.safe_area().map(|edge| edge / zoom(cx))
}

/// How much of the window's foot the keyboard covers.
pub fn keyboard(cx: &Cx<State>) -> f32 {
    cx.keyboard_inset() / zoom(cx)
}

/// What a sheet stands on and the window's height: the keyboard while it is up, else the system's bar.
pub fn sheet_insets(cx: &Cx<State>) -> (f32, f32) {
    let keyboard = keyboard(cx);
    (if keyboard > 0.0 { keyboard + space::MD } else { safe_area(cx)[2] }, cx.window_height())
}

/// A sheet over the screen's foot. `insets` are [`sheet_insets`]; closing it runs `close`. The shell dims what is under it.
pub fn sheet(title: &str, insets: (f32, f32), body: El, footer: Option<El>, close: fn(&mut State, &mut Tx)) -> El {
    let (bottom, height) = insets;
    let pulled = PULL.with(|pull| pull.smooth(GLIDE));
    let head = col()
        .key("sheet/head")
        .w_full()
        .on_drag(move |s: &mut State, d: &mut Drag, tx| pull(s, d, tx, close))
        .child(el().self_center().size(36.0, 4.0).radius(2.0).fill(theme::line_strong()).mb(space::SM))
        .child(
            row()
                .w_full()
                .pl(space::LG)
                .pr(space::SM)
                .gap(space::SM)
                .items_center()
                .child(text(title.to_owned()).role("heading").font(type_::SHEET_TITLE).color(theme::fg()).grow(1.0).truncate())
                .child(icon_button("sheet/close", "Close", icons::CLOSE, theme::muted()).on_press(close)),
        );
    col()
        .key("sheet")
        .role("dialog")
        .label(title)
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .max_h(height * SHEET_MAX)
        .pt(space::SM)
        .pb(bottom.max(space::LG))
        .corners([radius::LG, radius::LG, 0.0, 0.0])
        .fill(theme::panel())
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::line())
        .live_offset(pulled)
        .motion(GLIDE)
        .transition(Transition::move_edge(Edge::Bottom).springs(rune::SpringPair::new(GLIDE, Spring::new(0.24, 0.0))).fade_last(0.01))
        .modal_tx(true, close)
        .child(head)
        .child(scroller(format!("sheet/{title}")).shrink().child(col().w_full().px(space::SM).child(body.w_full())))
        .children(footer.map(|f| col().w_full().px(space::LG).pt(space::MD).child(f)))
}

/// Pulling a sheet down by its head closes it; let go early and it goes back.
fn pull(s: &mut State, d: &mut Drag, tx: &mut Tx, close: fn(&mut State, &mut Tx)) {
    PULL.with(|pulled| match d.phase {
        Phase::Down => tx.live_only(),
        Phase::Move => {
            pulled.snap([0.0, d.dy.max(0.0)]);
            tx.live_only();
        }
        Phase::Up => {
            pulled.set([0.0, 0.0]);
            if !d.cancelled() && (d.dy > 120.0 || (d.dy > 24.0 && d.velocity()[1] > 600.0)) {
                close(s, tx);
            }
        }
    });
}

/// A sheet that asks before it does something. `confirm` is its button's title, look and what it runs.
pub fn confirm_sheet(title: &str, insets: (f32, f32), body: El, confirm: (&str, Kind, Option<Icon>), run: fn(&mut State, &mut Tx)) -> El {
    let (label, kind, icon) = confirm;
    let footer = row()
        .w_full()
        .gap(space::SM)
        .justify_end()
        .child(button("sheet/cancel", "Cancel", Kind::Ghost, Look::default()).on_press(State::close_sheet))
        .child(button("sheet/confirm", label, kind, Look { icon, ..Look::default() }).on_press(run));
    sheet(title, insets, body, Some(footer), State::close_sheet)
}

/// A vertical scroll viewport. Give it its share of the height: `.grow(1.0)` for a screen's body.
pub fn scroller(key: impl Into<String>) -> El {
    col().key(key.into()).w_full().min_h(0.0).scroll(ScrollSpec { stick_bottom: false })
}

/// A screen's long list: only the rows on screen are built. `key` and `row` are given the state and a row's index.
pub fn rows(
    name: &str,
    count: usize,
    foot: f32,
    key: impl for<'a> Fn(&'a State, usize) -> std::borrow::Cow<'a, str> + 'static,
    row: impl Fn(&State, usize) -> El + 'static,
) -> El {
    scroller(format!("{name}/scroll"))
        .grow(1.0)
        .child(col().key(format!("{name}/rows")).w_full().pb(foot).growth(GrowthSpec::default()).virtual_rows(count, 92.0, key, row))
}

/// The title of a screen's header.
pub fn header_title(title: impl Into<String>) -> El {
    text(title.into()).role("heading").font(TextStyle::new(20.0, 600.0)).color(theme::fg()).grow(1.0).truncate()
}

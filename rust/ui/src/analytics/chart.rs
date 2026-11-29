//! Pieces the analytics charts share (settings/chart.tsx, analytics/shared.tsx): the tooltip that follows the pointer,
//! a colour's swatch, a tile, an empty state, a legend, the row of day labels under a chart, and dates and times as
//! Chromium's `toLocale…String` writes them in en-US (the page's locale where ui-compare runs; `dates.ts`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, Entity, Hsla, InteractiveElement, IntoElement, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, Rgba, SharedString, Styled, Window, anchored, deferred,
    div, point, px, rgb,
};
use huntaway_widgets::theme::{self, white};

use super::model::{Named, parts_of};
use crate::parts::{Weight, text};

/// A `#rrggbb` colour.
pub fn hex(s: &str) -> Rgba {
    rgb(u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0x6b6b7b))
}

/// Text on one line in a box as wide as Chromium makes it (`huntaway_widgets::text::sized_text`), measured as it's
/// drawn: for a row of labels, which GPUI would otherwise push a pixel right each.
#[derive(gpui::IntoElement)]
pub struct Label {
    text: SharedString,
    size: f32,
    weight: gpui::FontWeight,
}

/// `text` at `size` px in the sans, its width Chromium's.
pub fn label(text: impl Into<SharedString>, size: f32) -> Label {
    Label {
        text: text.into(),
        size,
        weight: gpui::FontWeight::NORMAL,
    }
}

impl Label {
    pub fn bold(mut self) -> Self {
        self.weight = gpui::FontWeight::BOLD;
        self
    }
}

impl gpui::RenderOnce for Label {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        huntaway_widgets::text::sized_text(window, self.text, theme::SANS, self.size, self.weight)
            .font_weight(self.weight)
    }
}

// ---- dates and times (en-US) -------------------------------------------------------------------------------------

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

fn month_short(m: u32) -> &'static str {
    &MONTHS[(m as usize + 11) % 12][..3]
}
fn weekday_short(d: u32) -> &'static str {
    &WEEKDAYS[d as usize % 7][..3]
}

/// `{ hour: "numeric" }`: "9 AM".
pub fn hour(t: i64) -> String {
    let p = parts_of(t);
    let (h, ampm) = twelve(p.hour);
    format!("{h} {ampm}")
}

fn twelve(h: u32) -> (u32, &'static str) {
    let ampm = if h < 12 { "AM" } else { "PM" };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    (h12, ampm)
}

/// `{ hour: "numeric", minute: "2-digit" }`: "9:05 AM" (`clock`).
pub fn clock(t: i64) -> String {
    let p = parts_of(t);
    let (h, ampm) = twelve(p.hour);
    format!("{h}:{:02} {ampm}", p.minute)
}

/// `{ day: "numeric", month: "short", year: "numeric" }`: "Nov 21, 2026".
pub fn day_month_year(t: i64) -> String {
    let p = parts_of(t);
    format!("{} {}, {}", month_short(p.month), p.day, p.year)
}

/// `{ month: "long", year: "numeric" }`: "November 2026".
pub fn month_year(t: i64) -> String {
    let p = parts_of(t);
    format!("{} {}", MONTHS[p.month as usize - 1], p.year)
}

/// `{ month: "long" }`: "November".
pub fn month_long(t: i64) -> String {
    MONTHS[parts_of(t).month as usize - 1].to_string()
}

/// `{ weekday: "short", day: "numeric" }`: "21 Sat".
pub fn day_weekday(t: i64) -> String {
    let p = parts_of(t);
    format!("{} {}", p.day, weekday_short(p.week_day))
}

/// `{ weekday: "short" }`: "Sat".
pub fn weekday(t: i64) -> String {
    weekday_short(parts_of(t).week_day).to_string()
}

/// `{ weekday: "short", day: "numeric", month: "short" }`: "Sat, Nov 21".
pub fn weekday_day_month(t: i64) -> String {
    let p = parts_of(t);
    format!(
        "{}, {} {}",
        weekday_short(p.week_day),
        month_short(p.month),
        p.day
    )
}

/// `{ weekday: "long", day: "numeric", month: "long", year: "numeric" }`: "Saturday, November 21, 2026".
pub fn full_date(t: i64) -> String {
    let p = parts_of(t);
    format!(
        "{}, {} {}, {}",
        WEEKDAYS[p.week_day as usize],
        MONTHS[p.month as usize - 1],
        p.day,
        p.year
    )
}

/// `toLocaleString` of `{ day: "numeric", month: "short", hour: "numeric", minute: "2-digit" }`: "Nov 21, 9:05 AM".
pub fn day_month_time(t: i64) -> String {
    let p = parts_of(t);
    format!("{} {}, {}", month_short(p.month), p.day, clock(t))
}

/// `{ day: "numeric", month: "short" }`: "Nov 21".
pub fn day_month(t: i64) -> String {
    let p = parts_of(t);
    format!("{} {}", month_short(p.month), p.day)
}

// ---- the tooltip -------------------------------------------------------------------------------------------------

type Content = Rc<dyn Fn() -> AnyElement>;

/// The tooltip a chart shows where the pointer is (`useTip`): one per page, which the charts' marks set as the pointer
/// moves over them and clear as it leaves.
#[derive(Default)]
pub struct Tip {
    at: Option<(Point<Pixels>, Content)>,
}

impl Tip {
    pub fn show(&mut self, at: Point<Pixels>, content: Content, cx: &mut Context<Self>) {
        self.at = Some((at, content));
        cx.notify();
    }
    pub fn hide(&mut self, cx: &mut Context<Self>) {
        if self.at.take().is_some() {
            cx.notify();
        }
    }
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some((at, content)) = self.at.clone() else {
            return div().into_any_element();
        };
        let flip = f32::from(at.x) > f32::from(window.viewport_size().width) - 300.;
        let pos = if flip {
            point(at.x - px(12.), at.y + px(14.))
        } else {
            point(at.x + px(14.), at.y + px(14.))
        };
        let anchor = if flip {
            gpui::Anchor::TopRight
        } else {
            gpui::Anchor::TopLeft
        };
        deferred(
            anchored().position(pos).anchor(anchor).child(
                div()
                    .max_w(px(320.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::line_strong())
                    .bg(theme::raised())
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .shadow(theme::shadow_xl(0.4))
                    .child(content()),
            ),
        )
        .with_priority(10)
        .into_any_element()
    }
}

/// `el` showing `content` in `tip` while the pointer is over it (`bind`).
pub fn bind<E: InteractiveElement + 'static>(
    el: E,
    tip: &Entity<Tip>,
    content: impl Fn() -> AnyElement + 'static,
) -> E {
    let content: Content = Rc::new(content);
    let (t1, t2) = (tip.clone(), tip.clone());
    el.on_mouse_move(move |e: &MouseMoveEvent, _, cx: &mut App| {
        let c = content.clone();
        t1.update(cx, |t, cx| t.show(e.position, c, cx));
    })
    .on_mouse_exit(move |_, _, cx: &mut App| t2.update(cx, |t, cx| t.hide(cx)))
}

// ---- small pieces ------------------------------------------------------------------------------------------------

/// A colour's square (`Swatch`): 10px, rounded 3px.
pub fn swatch(color: impl Into<Hsla>) -> Div {
    swatch_sized(color, 10.)
}

pub fn swatch_sized(color: impl Into<Hsla>, size: f32) -> Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(3.))
        .bg(color.into())
}

/// A figure with its label and hint (Report's and the other tabs' `tile`): `hero` is the bigger one.
pub fn tile(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    hero: bool,
) -> Div {
    tile_with(label, value, huntaway_a11y::text(hint), hero)
}

/// [`tile`], its hint an element.
pub fn tile_with(
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    hint: impl IntoElement,
    hero: bool,
) -> Div {
    div()
        .flex_1()
        // 98.5px in Chromium: its bottom edge snaps a half down the page.
        .h(px(99.))
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::alpha(theme::panel(), 0.6))
        .px(px(16.))
        .py(px(12.))
        .child(
            text(11.5, 17.25)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(label)),
        )
        .child(
            text(if hero { 26. } else { 20. }, 32.)
                .mt(px(4.))
                .semibold()
                .child(huntaway_a11y::text(value)),
        )
        .child(
            text(11.5, 17.25)
                .mt(px(2.))
                .text_color(theme::faint())
                .child(hint),
        )
}

/// A row of four tiles (`grid grid-cols-2 gap-3 md:grid-cols-4`): two rows of two under 768px.
pub fn tiles(window: &Window, items: Vec<Div>) -> Div {
    let wide = f32::from(window.viewport_size().width) >= 768.;
    if wide {
        return div().flex().gap(px(12.)).children(items);
    }
    let mut rows = vec![];
    let mut it = items.into_iter();
    while let Some(a) = it.next() {
        rows.push(div().flex().gap(px(12.)).child(a).children(it.next()));
    }
    div().flex().flex_col().gap(px(12.)).children(rows)
}

/// Nothing to show (`Empty`): a dashed box with a word.
pub fn empty(words: impl Into<SharedString>, py: f32) -> Div {
    div()
        .rounded(px(8.))
        .border_1()
        .border_dashed()
        .border_color(theme::line())
        .px(px(16.))
        .py(px(py))
        .text_center()
        .text_size(px(12.5))
        .line_height(px(18.75))
        .text_color(theme::faint())
        .child(huntaway_a11y::text(words))
}

/// A section's heading (`h2 text-[13px] font-medium`).
pub fn heading(words: impl Into<SharedString>) -> Div {
    text(13., 19.5).child(huntaway_a11y::text(words))
}

/// The projects shown and what they are (`Legend`), with more after them.
pub fn legend(named: &Named, ids: &[String], more: Option<AnyElement>) -> Div {
    div()
        .mt(px(12.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(16.))
        .gap_y(px(4.))
        .text_size(px(11.5))
        .line_height(px(17.25))
        .text_color(theme::muted())
        .children(ids.iter().filter_map(|id| named.projects.get(id)).map(|p| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(swatch(hex(p.color)))
                .child(huntaway_a11y::text(p.name.clone()))
        }))
        .children(more)
}

/// A chart's frame: `rounded-lg border border-line bg-panel/60 p-4`.
pub fn frame() -> Div {
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::alpha(theme::panel(), 0.6))
        .p(px(16.))
}

/// A bar's hover (`hover:bg-white/[0.03]`).
pub fn bar_hover() -> Hsla {
    white(0.03)
}

/// The row of day labels under a chart with a column for each of `days` (Report's and TokenStats' `DayLabels`): at most
/// 16 of them, with the weekday for a week or less; `left` is the axis's width, `today` the day to mark.
pub fn day_labels(days: &[i64], left: f32, today: Option<&str>) -> Div {
    let every = days.len().div_ceil(16).max(1);
    div()
        .mt(px(4.))
        .flex()
        .gap(px(2.))
        .pl(px(left))
        .children(days.iter().enumerate().map(|(i, &d)| {
            let label = if i % every == 0 {
                if days.len() <= 7 {
                    day_weekday(d)
                } else {
                    parts_of(d).day.to_string()
                }
            } else {
                String::new()
            };
            let is_today = today.is_some_and(|k| super::model::day_key(d) == k);
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_center()
                .text_size(px(10.5))
                .line_height(px(15.75))
                .text_color(if is_today {
                    theme::fg()
                } else {
                    theme::faint()
                })
                .child(huntaway_a11y::text(label))
        }))
}

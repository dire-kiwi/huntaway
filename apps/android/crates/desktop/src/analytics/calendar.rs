//! The days of a month or a week, and what one of them had (apps/web/src/components/settings/analytics/Calendar.tsx).

use std::collections::HashMap;

use huntaway_client::logic::analytics::{DayOf, HOUR, Range, View, by_day, hm, lanes, merged, plural};
use huntaway_client::logic::time::Day;
use rune::tok::TextStyle;
use rune::{Color, El, Tx, col, el, row, spacer, text};

use super::parts::{boxed, legend, section, swatch, title};
use super::report::{color_of, log, ran, shown, span_tip, tasks, timeline};
use crate::state::State;
use crate::theme;
use crate::ui;

const HOUR_HIGH: f32 = 36.0;
const AXIS: f32 = 52.0;
pub const WEEK: &str = "analytics/week";

/// The weeks that the month of `day` is in.
pub fn month(day: Day) -> Range {
    Range { from: day.plus_months(0).monday(), to: day.plus_months(1).plus(-1).monday().plus(7) }
}

fn small(said: impl Into<String>, size: f32, ink: Color) -> El {
    text(said.into()).font(TextStyle::new(size, 400.0)).color(ink)
}

fn pick(day: Day) -> impl Fn(&mut State) {
    move |s: &mut State| s.analytics.chosen = Some(Some(day))
}

pub fn month_grid(s: &State, v: &View, days: &HashMap<Day, DayOf>, anchor: Day, chosen: Option<Day>, width: f32) -> El {
    let today = s.zone.day_at(s.now);
    let most = days.values().map(|d| d.total).max().unwrap_or(0).max(HOUR);
    let all: i64 = days.iter().filter(|(d, _)| d.same_month(anchor)).map(|(_, d)| d.total).sum();
    let wide = (width - 2.0) / 7.0;
    let cell = |day: Day| {
        let (of, own) = (days.get(&day), day.same_month(anchor));
        let mut projects = of.map(|d| d.projects.clone()).unwrap_or_default();
        projects.sort_by_key(|(_, ms)| std::cmp::Reverse(*ms));
        let total = of.map_or(0, |d| d.total);
        let (fill, ink) = match (day == today, own) {
            (true, _) => (theme::accent_strong(), Color::WHITE),
            (_, true) => (Color::TRANSPARENT, theme::muted()),
            _ => (Color::TRANSPARENT, theme::faint().alpha(0.6)),
        };
        let number = row().center().h(20.0).min_w(20.0).px(4.0).radius(10.0).fill(fill).child(small(day.of_month().to_string(), 11.5, ink));
        let said = (total > 0).then(|| text(hm(total)).font(TextStyle::new(11.5, 500.0)).color(if own { theme::fg() } else { theme::muted() }));
        let bar = (total > 0).then(|| {
            let parts = projects.iter().map(|(p, ms)| el().h(4.0).w(0.0).grow(*ms as f32 / total as f32).fill(Color::srgb(v.names.projects[*p].color)));
            row().w(((wide - 17.0) * total as f32 / most as f32).max(4.0)).h(4.0).gap(2.0).radius(2.0).clip_rounded(2.0).children(parts)
        });
        let lines = projects.iter().take(3).map(|(p, ms)| {
            let p = &v.names.projects[*p];
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(swatch(p.color).size(8.0, 8.0))
                .child(small(p.name.clone(), 11.0, theme::muted()).w(0.0).grow(1.0).truncate())
                .child(small(hm(*ms), 11.0, theme::faint()))
        });
        let rest = projects.len().checked_sub(3).filter(|n| *n > 0).map(|n| small(format!("+{n} more"), 10.5, theme::faint()));
        let prompts = of.filter(|d| d.prompts > 0).map(|d| small(plural(d.prompts, "prompt"), 10.5, theme::faint()));
        let line = if chosen == Some(day) { theme::accent() } else { theme::line().alpha(0.6) };
        ui::tap(format!("day/{day}"), day.say("%A %-d %B"))
            .a11y_selected(chosen == Some(day))
            .w(wide)
            .min_h(98.0)
            .fill(if own { theme::panel() } else { theme::bg() })
            .border(if chosen == Some(day) { 1.0 } else { 0.5 }, line)
            .hover(theme::raised())
            .items_stretch()
            .child(
                col()
                    .w_full()
                    .padding(8.0)
                    .gap(4.0)
                    .child(row().w_full().items_center().child(number).child(spacer()).children(said))
                    .children(bar)
                    .children(lines)
                    .children(rest)
                    .child(spacer())
                    .children(prompts),
            )
            .on_press(pick(day))
    };
    let month = month(anchor);
    let names = month.from.until(month.from.plus(7)).map(|d| row().w(wide).px(8.0).py(6.0).child(small(d.say("%a"), 11.0, theme::faint())));
    let mut grid = vec![row().key("names").w_full().fill(theme::panel()).children(names)];
    let mut monday = month.from;
    while monday < month.to {
        grid.push(row().key(format!("week/{monday}")).w_full().items_stretch().children(monday.until(monday.plus(7)).map(cell)));
        monday = monday.plus(7);
    }
    let head = row().gap(8.0).items_center().child(title(&anchor.say("%B"))).child(small(format!("{} active", hm(all)), 12.0, theme::faint()));
    section("month", head, [boxed(grid).clip_rounded(8.0)])
}

/// The hour that the week begins to show from: the one before anything happened.
pub fn first_hour(s: &State, v: &View) -> f32 {
    let hour = |(day, span): (Day, huntaway_client::logic::analytics::Span)| (span.start - s.zone.starts(day)) as f32 / HOUR as f32;
    let first = by_day(&v.spans, &s.zone).into_iter().map(hour).reduce(f32::min).unwrap_or(8.0);
    (first.floor() - 1.0).max(0.0)
}

/// Shows what there is of a week that has just come.
pub fn reveal(s: &State, v: &View, tx: &mut Tx) {
    tx.scroll_to_instant(WEEK, 0.0, (first_hour(s, v) * HOUR_HIGH - 8.0).max(0.0));
}

pub fn week_grid(s: &State, v: &View, days: &HashMap<Day, DayOf>, chosen: Option<Day>, width: f32) -> El {
    let today = s.zone.day_at(s.now);
    let wide = (width - 2.0 - AXIS) / 7.0;
    let blocks = by_day(&merged(&v.spans), &s.zone);
    let runs = by_day(&v.runs, &s.zone);
    let heads = v.range.days().map(|day| {
        let total = days.get(&day).map_or(0, |d| d.total);
        let ink = if day == today { theme::accent() } else { theme::muted() };
        let said = if total > 0 { text(hm(total)).font(TextStyle::new(12.0, 500.0)).color(theme::fg()) } else { small("—", 12.0, theme::faint()) };
        ui::tap(format!("day/{day}"), day.say("%A %-d %B"))
            .a11y_selected(chosen == Some(day))
            .w(wide)
            .px(8.0)
            .py(6.0)
            .fill(if chosen == Some(day) { theme::raised() } else { Color::TRANSPARENT })
            .hover(theme::raised())
            .child(col().gap(2.0).child(small(day.say("%a %-d"), 11.5, ink)).child(said))
            .on_press(pick(day))
    });
    let hours = (0..24_i8).map(|h| {
        let said = if h == 0 { String::new() } else { s.zone.say_ms(s.zone.hour(v.range.from, h), "%H:%M") };
        row().key(format!("hour/{h}")).absolute(0.0, f32::from(h) * HOUR_HIGH - 7.0).w(AXIS - 8.0).h(14.0).child(spacer()).child(small(
            said,
            10.5,
            theme::faint(),
        ))
    });
    let column = |day: Day| {
        let starts = s.zone.starts(day);
        let at = |ms: i64| (ms - starts) as f32 / HOUR as f32 * HOUR_HIGH;
        let mut of = el()
            .key(format!("column/{day}"))
            .label(day.say("%A %-d %B"))
            .w(wide)
            .h(24.0 * HOUR_HIGH)
            .fill(if chosen == Some(day) { theme::hover() } else { Color::TRANSPARENT })
            .child(el().absolute(0.0, 0.0).size(1.0, 24.0 * HOUR_HIGH).fill(theme::line()))
            .children((1..24_u8).map(|h| el().absolute(0.0, f32::from(h) * HOUR_HIGH).size(wide, 1.0).fill(theme::fg().alpha(0.04)).inert()));
        for (i, (_, it)) in blocks.iter().filter(|(d, _)| *d == day).enumerate() {
            let (high, t) = ((at(it.end) - at(it.start) - 1.0).max(3.0), v.names.tasks.get(&it.task));
            let word = |said: &str| text(said.to_owned()).font(TextStyle::new(10.5, 400.0).lh(13.0)).color(Color::WHITE).w_full().truncate();
            let tip = span_tip(s, v, it, "Prompting");
            of = of.child(
                col()
                    .key(format!("block/{i}"))
                    .role("img")
                    .label(tip.clone())
                    .help(tip)
                    .absolute(4.0, at(it.start))
                    .size((wide - 20.0).max(8.0), high)
                    .px(4.0)
                    .radius(4.0)
                    .clip_rounded(4.0)
                    .fill(color_of(v, &it.task))
                    .children(t.filter(|_| high >= 14.0).map(|t| word(t.short())))
                    .children(t.filter(|_| high >= 28.0).map(|t| word(&t.title))),
            );
        }
        let mine: Vec<_> = runs.iter().filter(|(d, _)| *d == day).map(|(_, r)| r.clone()).collect();
        for (n, lane) in lanes(&mine).iter().take(3).enumerate() {
            of = of.children(lane.iter().enumerate().map(|(i, it)| {
                let tip = span_tip(s, v, it, ran(it));
                el().key(format!("run/{n}/{i}"))
                    .role("img")
                    .label(tip.clone())
                    .help(tip)
                    .absolute(wide - 5.0 - n as f32 * 4.0, at(it.start))
                    .size(3.0, (at(it.end) - at(it.start) - 1.0).max(3.0))
                    .radius(1.5)
                    .fill(color_of(v, &it.task).alpha(0.7))
            }));
        }
        of.on_press(pick(day))
    };
    let body = row().w_full().h(24.0 * HOUR_HIGH).child(el().w(AXIS).h_full().children(hours)).children(v.range.days().map(column));
    let foot = legend(shown(v, v.spans.iter()), "Blocks: you prompting · thin bars: agents running");
    boxed([
        row().key("heads").w_full().child(el().w(AXIS)).children(heads),
        ui::line(),
        ui::scroller(WEEK).w_full().h(560.0).child(body),
        ui::line(),
        col().w_full().px(12.0).pb(8.0).child(foot),
    ])
    .key("week")
}

pub fn day(s: &State, v: &View, day: Day, width: f32) -> El {
    let v = v.of_day(day, &s.zone);
    let some = !v.events.is_empty() || !v.runs.is_empty();
    let body = [Some(timeline(s, &v, day, width)), some.then(|| tasks(s, &v, width)), some.then(|| log(s, &v, "Prompts", true))];
    section("day", title(&day.say("%A %-d %B %Y")), body.into_iter().flatten()).gap(16.0)
}

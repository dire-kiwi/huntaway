//! The Calendar tab (analytics/Calendar.tsx): a month's grid or a week's, and the picked day's detail.

use gpui::{
    AnyElement, Context, Div, ElementId, IntoElement, ParentElement, Styled, Window, div, point,
    prelude::*, px,
};
use huntaway_widgets::theme::{self, alpha, white};
use indexmap::IndexMap;

use super::chart::{self, bind, hex, legend, swatch_sized};
use super::model::{
    HOUR, NEUTRAL, Range, Span, View, add_days, day_key, hm, lanes, local_day, merge_spans,
    parts_of, split_by_day, start_of_day,
};
use super::report::{prompt_log, task_table};
use super::timeline::{day_timeline, hour_label, span_tip};
use super::{Analytics, CalMode};
use crate::parts::text;

#[derive(Default, Clone)]
struct Day {
    total: i64,
    prompts: usize,
    projects: IndexMap<String, i64>,
}

/// Active time per day and project, and prompts per day (`useDays`).
fn days_of(view: &View) -> IndexMap<String, Day> {
    let named = &view.data.named;
    let mut by_day: IndexMap<String, Day> = IndexMap::new();
    for s in view.spans.iter().flat_map(split_by_day) {
        let d = by_day.entry(day_key(s.start)).or_default();
        let pid = named.project_of(&s.task_id).id;
        d.total += s.end - s.start;
        *d.projects.entry(pid).or_default() += s.end - s.start;
    }
    for e in &view.events {
        by_day.entry(day_key(e.at)).or_default().prompts += 1;
    }
    by_day
}

pub(super) fn calendar(
    page: &mut Analytics,
    view: &View,
    range: Range,
    window: &mut Window,
    cx: &mut Context<Analytics>,
) -> Vec<AnyElement> {
    let mut out = vec![match page.cal_mode {
        CalMode::Month => month_grid(page, view, cx),
        CalMode::Week => week_grid(page, view, range.from, window, cx),
    }];
    if let Some(day) = page.selected
        && day >= range.from
        && day < range.to
    {
        out.push(day_detail(page, view, day, cx));
    }
    out
}

fn weekdays() -> Vec<String> {
    // 1 January 2024 was a Monday.
    (0..7)
        .map(|i| chart::weekday(local_day(2024, 1, 1 + i)))
        .collect()
}

fn month_grid(page: &Analytics, view: &View, cx: &mut Context<Analytics>) -> AnyElement {
    let named = &view.data.named;
    let by_day = days_of(view);
    let month = parts_of(page.anchor).month;
    let days: Vec<i64> = super::model::days_between(view.from, view.to);
    let max = by_day
        .values()
        .map(|d| d.total)
        .max()
        .unwrap_or(0)
        .max(HOUR);
    let today = day_key(page.now(cx));
    let month_total: i64 = days
        .iter()
        .filter(|d| parts_of(**d).month == month)
        .map(|d| by_day.get(&day_key(*d)).map_or(0, |x| x.total))
        .sum();
    let this = cx.entity().downgrade();
    let cell = |d: i64| -> Div {
        let k = day_key(d);
        let info = by_day.get(&k).cloned().unwrap_or_default();
        let in_month = parts_of(d).month == month;
        let mut top: Vec<(String, i64)> = info
            .projects
            .iter()
            .map(|(p, ms)| (p.clone(), *ms))
            .collect();
        top.sort_by_key(|x| std::cmp::Reverse(x.1));
        let t = this.clone();
        let is_today = k == today;
        let selected = page.selected == Some(d);
        let color = |p: &str| hex(named.projects.get(p).map_or(NEUTRAL, |p| p.color));
        let has = info.total > 0;
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id(ElementId::Name(format!("month-day-{d}").into()))
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_h(px(96.))
                    .p(px(8.))
                    .when(in_month, |e| {
                        e.bg(theme::panel()).hover(|s| s.bg(theme::raised()))
                    })
                    .when(!in_month, |e| {
                        e.bg(theme::bg()).hover(|s| s.bg(theme::panel()))
                    })
                    .on_click(move |_, _, cx| {
                        let _ = t.update(cx, |p, cx| p.select_day(d, cx));
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(11.5))
                            .line_height(px(17.25))
                            .child(
                                div()
                                    .flex()
                                    .h(px(20.))
                                    .min_w(px(20.))
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .when(is_today, |e| {
                                        e.bg(theme::accent_strong())
                                            .px(px(4.))
                                            .text_color(gpui::white())
                                    })
                                    .when(!is_today && in_month, |e| e.text_color(theme::muted()))
                                    .when(!is_today && !in_month, |e| {
                                        e.text_color(alpha(theme::faint(), 0.6))
                                    })
                                    .child(parts_of(d).day.to_string()),
                            )
                            .when(has, |e| {
                                e.child(
                                    div()
                                        .ml_auto()
                                        .when(!in_month, |e| e.text_color(theme::muted()))
                                        .child(hm(info.total)),
                                )
                            }),
                    )
                    .when(has, |e| {
                        // How full the day was, against the busiest day shown.
                        e.child(
                            div()
                                .flex()
                                .h(px(4.))
                                .w(gpui::relative((info.total as f64 / max as f64) as f32))
                                .gap(px(2.))
                                .overflow_hidden()
                                .rounded_full()
                                .bg(white(0.05))
                                .children(top.iter().map(|(p, ms)| {
                                    div()
                                        .h_full()
                                        .flex_grow(*ms as f32)
                                        .flex_shrink(1.)
                                        .flex_basis(px(0.))
                                        .bg(color(p))
                                })),
                        )
                        .children(top.iter().take(3).map(|(p, ms)| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(11.))
                                .line_height(px(16.5))
                                .text_color(theme::muted())
                                .child(swatch_sized(color(p), 8.))
                                .child(
                                    div().flex_1().min_w_0().truncate().child(
                                        named
                                            .projects
                                            .get(p)
                                            .map_or(String::new(), |p| p.name.clone()),
                                    ),
                                )
                                .child(div().text_color(theme::faint()).child(hm(*ms)))
                        }))
                        .when(top.len() > 3, |e| {
                            e.child(
                                text(10.5, 15.75)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(format!("+{} more", top.len() - 3))),
                            )
                        })
                    })
                    .when(info.prompts > 0, |e| {
                        e.child(
                            text(10.5, 15.75)
                                .mt_auto()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(format!(
                                    "{} prompt{}",
                                    info.prompts,
                                    if info.prompts == 1 { "" } else { "s" }
                                ))),
                        )
                    }),
            )
            .when(selected, |e| {
                e.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_1()
                        .border_color(theme::accent()),
                )
            })
    };
    let weeks: Vec<Div> = days
        .chunks(7)
        .map(|w| {
            div()
                .flex()
                .gap(px(1.))
                .children(w.iter().map(|d| cell(*d)))
        })
        .collect();
    div()
        .child(
            div()
                // Baselines aligned make the row 20.25px in Chromium.
                .mb(px(9.))
                .flex()
                .items_baseline()
                .gap(px(8.))
                .child(text(13., 19.5).child(chart::month_long(page.anchor)))
                .child(
                    text(12., 18.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!("{} active", hm(month_total)))),
                ),
        )
        .child(
            div()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .child(
                    div()
                        .flex()
                        .border_b_1()
                        .border_color(theme::line())
                        .bg(theme::panel())
                        .text_size(px(11.))
                        .line_height(px(16.5))
                        .text_color(theme::faint())
                        .children(weekdays().into_iter().map(|w| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(8.))
                                .py(px(6.))
                                .child(huntaway_a11y::text(w))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .bg(theme::line())
                        .children(weeks),
                ),
        )
        .into_any_element()
}

const HOUR_PX: f32 = 36.;

/// The hour before the earliest of `blocks`, or 7am without any.
fn first_hour_of(blocks: &[Span]) -> f32 {
    let first = blocks
        .iter()
        .map(|b| (b.start - start_of_day(b.start)) as f64 / HOUR as f64)
        .fold(f64::INFINITY, f64::min);
    let first = if first.is_finite() { first } else { 8. };
    (first.floor() - 1.).max(0.) as f32
}

fn week_grid(
    page: &mut Analytics,
    view: &View,
    from: i64,
    _window: &mut Window,
    cx: &mut Context<Analytics>,
) -> AnyElement {
    let named = &view.data.named;
    let by_day = days_of(view);
    let days: Vec<i64> = (0..7).map(|i| add_days(from, i)).collect();
    let blocks: Vec<Span> = merge_spans(&view.spans)
        .iter()
        .flat_map(split_by_day)
        .collect();
    let runs: Vec<_> = view.runs.iter().flat_map(split_by_day).collect();
    let today = day_key(page.now(cx));
    // Open at the start of the earliest work this week (or 8am), worked out again for another week or what was loaded.
    let data_id = std::rc::Rc::as_ptr(&view.data) as usize;
    if page
        .week_opened
        .is_none_or(|(f, d, _)| f != from || d != data_id)
    {
        let first = first_hour_of(&blocks);
        page.week_opened = Some((from, data_id, first));
        page.week_scroll
            .set_offset(point(px(0.), -px((first * HOUR_PX - 8.).max(0.))));
    }
    let this = cx.entity().downgrade();
    let pos = |start: i64, end: i64| {
        let d0 = start_of_day(start);
        let top = ((start - d0) as f64 / HOUR as f64) as f32 * HOUR_PX;
        // Less a pixel, so back-to-back blocks keep a gap between them.
        let height = (((end - start) as f64 / HOUR as f64) as f32 * HOUR_PX - 1.).max(3.);
        (top, height)
    };
    let header = div()
        .flex()
        .border_b_1()
        .border_color(theme::line())
        .child(div().w(px(48.)).flex_none())
        .children(days.iter().map(|&d| {
            let info = by_day.get(&day_key(d));
            let t = this.clone();
            let is_today = day_key(d) == today;
            div()
                .id(ElementId::Name(format!("week-head-{d}").into()))
                .flex_1()
                .min_w_0()
                .border_l_1()
                .border_color(theme::line())
                .px(px(8.))
                .py(px(6.))
                .hover(|s| s.bg(theme::raised()))
                .when(page.selected == Some(d), |e| e.bg(theme::raised()))
                .on_click(move |_, _, cx| {
                    let _ = t.update(cx, |p, cx| p.select_day(d, cx));
                })
                .child(
                    text(11.5, 17.25)
                        .text_color(if is_today {
                            theme::accent()
                        } else {
                            theme::muted()
                        })
                        .child(chart::day_weekday(d)),
                )
                .child(match info.filter(|i| i.total > 0) {
                    Some(i) => text(12., 18.).child(hm(i.total)),
                    None => text(12., 18.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("—")),
                })
        }));
    let hours_col = div()
        .relative()
        .w(px(48.))
        .flex_none()
        .children((1..24).map(|h| {
            div()
                .absolute()
                .right(px(8.))
                .top(px(h as f32 * HOUR_PX - 7.875))
                .child(
                    text(10.5, 15.75)
                        .whitespace_nowrap()
                        .text_color(theme::faint())
                        .child(hour_label(from, h)),
                )
        }));
    let columns = days.iter().map(|&d| {
        let k = day_key(d);
        let t = this.clone();
        let day_blocks: Vec<&Span> = blocks.iter().filter(|b| day_key(b.start) == k).collect();
        let day_runs: Vec<_> = runs
            .iter()
            .filter(|r| day_key(r.start) == k)
            .cloned()
            .collect();
        let run_lanes: Vec<_> = lanes(&day_runs).into_iter().take(3).collect();
        div()
            .id(ElementId::Name(format!("week-col-{d}").into()))
            .relative()
            .flex_1()
            .min_w_0()
            .border_l_1()
            .border_color(theme::line())
            .when(page.selected == Some(d), |e| e.bg(white(0.015)))
            .on_click(move |_, _, cx| {
                let _ = t.update(cx, |p, cx| p.select_day(d, cx));
            })
            .children((0..24).map(|h| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(h as f32 * HOUR_PX))
                    .h(px(1.))
                    .bg(white(0.04))
            }))
            .children(day_blocks.iter().map(|b| {
                let (top, height) = pos(b.start, b.end);
                let task = named.tasks.get(&b.task_id);
                let key = task.map_or(String::new(), |t| {
                    if t.kind == "scratch" {
                        "chat".into()
                    } else {
                        t.key.clone()
                    }
                });
                let title = task.map_or(String::new(), |t| t.title.clone());
                let data = view.data.clone();
                let (id, s, e) = (b.task_id.clone(), b.start, b.end);
                bind(
                    div()
                        .id(ElementId::Name(format!("block-{}", b.start).into()))
                        .absolute()
                        .top(px(top))
                        .h(px(height))
                        .left(px(4.))
                        .right(px(12.))
                        .overflow_hidden()
                        .rounded(px(4.))
                        .px(px(4.))
                        .text_size(px(10.5))
                        .line_height(px(10.5 * 1.25))
                        .text_color(gpui::white())
                        .bg(hex(named.color_of(&b.task_id)))
                        .when(height >= 14., |e| {
                            e.child(
                                div()
                                    .font_family(theme::MONO)
                                    .child(huntaway_a11y::text(key)),
                            )
                        })
                        .when(height >= 28., |e| {
                            e.child(
                                div()
                                    .truncate()
                                    .opacity(0.9)
                                    .child(huntaway_a11y::text(title)),
                            )
                        }),
                    &page.tip,
                    move || span_tip(&data.named, &id, s, e, "Prompting"),
                )
            }))
            .children(run_lanes.iter().enumerate().flat_map(|(li, lane)| {
                lane.iter()
                    .map(|r| {
                        let (top, height) = pos(r.start, r.end);
                        let data = view.data.clone();
                        let (id, s, e, running) = (r.task_id.clone(), r.start, r.end, r.running);
                        bind(
                            div()
                                .id(ElementId::Name(format!("lane-{li}-{}", r.start).into()))
                                .absolute()
                                .top(px(top))
                                .h(px(height))
                                .w(px(3.))
                                .right(px(2. + li as f32 * 4.))
                                .rounded_full()
                                .bg(alpha(hex(named.color_of(&r.task_id)), 0.7)),
                            &page.tip,
                            move || {
                                span_tip(
                                    &data.named,
                                    &id,
                                    s,
                                    e,
                                    if running {
                                        "Agent running"
                                    } else {
                                        "Agent ran"
                                    },
                                )
                            },
                        )
                        .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }))
    });
    let shown: Vec<String> = named
        .projects
        .values()
        .filter(|p| {
            blocks
                .iter()
                .any(|b| named.project_of(&b.task_id).id == p.id)
        })
        .map(|p| p.id.clone())
        .collect();
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(alpha(theme::panel(), 0.6))
        .child(header)
        .child(
            div()
                .id("week-scroll")
                .relative()
                .max_h(px(560.))
                .overflow_y_scroll()
                .track_scroll(&page.week_scroll)
                .child(
                    div()
                        .relative()
                        .flex()
                        .h(px(24. * HOUR_PX))
                        .child(hours_col)
                        .children(columns),
                ),
        )
        .child(
            div()
                .border_t_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(8.))
                .child(legend(
                    named,
                    &shown,
                    Some(
                        div()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(
                                "Blocks: you prompting · thin bars: agents running",
                            ))
                            .into_any_element(),
                    ),
                )),
        )
        .into_any_element()
}

fn day_detail(page: &Analytics, view: &View, day: i64, cx: &mut Context<Analytics>) -> AnyElement {
    let day_view = view.day(day);
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(text(13., 19.5).child(chart::full_date(day)))
        .child(day_timeline(&day_view, day, &page.tip, cx));
    if !day_view.events.is_empty() || !day_view.runs.is_empty() {
        col = col
            .child(task_table(page, &day_view, "day", cx))
            .child(prompt_log(
                page,
                &day_view.events,
                &view.data.named,
                true,
                cx,
            ));
    }
    col.into_any_element()
}

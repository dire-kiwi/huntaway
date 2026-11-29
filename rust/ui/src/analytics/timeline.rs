//! One day: when you were prompting (and on what), and when agents ran (analytics/DayTimeline.tsx); and the tooltip
//! of a span of time (shared.tsx's `SpanTip`).

use gpui::{
    AnyElement, Context, Div, Entity, IntoElement, ParentElement, Styled, div, prelude::*, px,
    relative,
};
use huntaway_widgets::theme::{self, alpha, white};

use super::Analytics;
use super::chart::{self, Tip, bind, empty, frame, hex, legend, swatch};
use super::model::{HOUR, Named, Spanned, View, add_days, at_hour, clip, hm, lanes, merge_spans};
use crate::parts::text;

/// An hour's label (`hourLabel`): "9 AM".
pub(super) fn hour_label(day: i64, h: u32) -> String {
    chart::hour(at_hour(day, h))
}

/// What a span of time on a task was (`SpanTip`): its project's swatch and the task's key, its title, and when.
pub(super) fn span_tip(
    named: &Named,
    task_id: &str,
    start: i64,
    end: i64,
    label: &str,
) -> AnyElement {
    let t = named.tasks.get(task_id);
    let p = named.project_of(task_id);
    div()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(swatch(hex(p.color)))
                .child(
                    div()
                        .font_family(theme::MONO)
                        .text_size(px(11.5))
                        .text_color(theme::muted())
                        .child(t.map_or_else(|| "Deleted".to_string(), |t| t.key.clone())),
                ),
        )
        .when_some(t.filter(|t| t.kind != "scratch"), |d, t| {
            d.child(
                div()
                    .mt(px(2.))
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(t.title.clone())),
            )
        })
        .child(
            div()
                .mt(px(4.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "{label} · {}–{} · {}",
                    chart::clock(start),
                    chart::clock(end),
                    hm(end - start)
                ))),
        )
        .into_any_element()
}

/// The thin lines at each hour shown (`HourLines`): from 4px above to 4px below the row.
fn hour_lines(hours: &[u32], start_h: u32, span: u32) -> Vec<AnyElement> {
    hours
        .iter()
        .map(|&h| {
            div()
                .absolute()
                .top(px(-4.))
                .bottom(px(-4.))
                .left(relative((h - start_h) as f32 / span as f32))
                .border_l_1()
                .border_color(white(0.05))
                .into_any_element()
        })
        .collect()
}

/// A block from `x` (a fraction of the row) `w` wide, less a pixel so back-to-back blocks keep a gap, at least 2px.
fn block(x: f32, w: f32, top: f32, height: f32, radius: f32, color: gpui::Hsla) -> Div {
    div()
        .absolute()
        .top(px(top))
        .left(relative(x))
        .w(relative(w))
        .min_w(px(3.))
        .h(px(height))
        .pr(px(1.))
        .child(div().size_full().rounded(px(radius)).bg(color))
}

/// The day `day` of `view` (its spans and runs clipped to it).
pub(super) fn day_timeline(
    view: &View,
    day: i64,
    tip: &Entity<Tip>,
    _cx: &mut Context<Analytics>,
) -> AnyElement {
    let named = &view.data.named;
    let end = add_days(day, 1);
    let mine: Vec<_> = merge_spans(&view.spans)
        .iter()
        .filter_map(|s| clip(s, day, end))
        .collect();
    let runs: Vec<_> = view.runs.iter().filter_map(|s| clip(s, day, end)).collect();
    let events: Vec<_> = view
        .events
        .iter()
        .filter(|e| e.at >= day && e.at < end)
        .cloned()
        .collect();
    let run_lanes: Vec<_> = lanes(&runs).into_iter().take(6).collect();
    if mine.is_empty() && runs.is_empty() {
        return empty("No activity on this day", 24.).into_any_element();
    }
    // Show the working hours, padded, rather than the whole day.
    let times: Vec<i64> = mine
        .iter()
        .flat_map(|s| [s.start, s.end])
        .chain(runs.iter().flat_map(|s| [s.start, s.end]))
        .collect();
    let lo = *times.iter().min().unwrap_or(&day);
    let hi = *times.iter().max().unwrap_or(&day);
    let first_h = (((lo - day) as f64 / HOUR as f64).floor() as i64 - 1).max(0);
    let last_h = (((hi - day) as f64 / HOUR as f64).ceil() as i64 + 1).min(24);
    let span = (last_h - first_h).max(6);
    let start_h = first_h.min(24 - span).max(0);
    let (span, start_h) = (span as u32, start_h as u32);
    let x = |t: i64| (((t - day) as f64 / HOUR as f64 - start_h as f64) / span as f64) as f32;
    let w = |s: i64, e: i64| ((e - s) as f64 / HOUR as f64 / span as f64) as f32;
    let step = if span > 12 { 2 } else { 1 };
    let hours: Vec<u32> = (start_h..=start_h + span).step_by(step).collect();
    let shown: Vec<String> = named
        .projects
        .values()
        .filter(|p| {
            mine.iter()
                .map(|s| s.task_id.as_str())
                .chain(runs.iter().map(|s| s.task_id.as_str()))
                .any(|id| named.project_of(id).id == p.id)
        })
        .map(|p| p.id.clone())
        .collect();

    let label_col = |words: &'static str, pt: f32| {
        div()
            .w(px(64.))
            .flex_none()
            .pt(px(pt))
            .text_size(px(11.5))
            .line_height(px(17.25))
            .text_color(theme::muted())
            .child(huntaway_a11y::text(words))
    };
    let hour_row = div().flex().child(div().w(px(64.)).flex_none()).child(
        div()
            .relative()
            .flex_1()
            .h(px(16.))
            .children(hours.iter().map(|&h| {
                div()
                    .absolute()
                    .top_0()
                    .left(relative((h - start_h) as f32 / span as f32))
                    .w(px(0.))
                    .flex()
                    .justify_center()
                    .child(
                        text(10.5, 15.75)
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(theme::faint())
                            .child(hour_label(day, h)),
                    )
            })),
    );
    let you = div().flex().child(label_col("You", 4.)).child(
        div()
            .relative()
            .flex_1()
            .h(px(28.))
            .children(hour_lines(&hours, start_h, span))
            .children(mine.iter().map(|s| {
                let (id, a, b) = (s.task_id.clone(), s.start, s.end);
                let n = view.data.clone();
                bind(
                    block(
                        x(s.start),
                        w(s.start, s.end),
                        0.,
                        20.,
                        4.,
                        hex(named.color_of(&s.task_id)).into(),
                    )
                    .id(gpui::ElementId::Name(format!("you-{}", s.start).into())),
                    tip,
                    move || span_tip(&n.named, &id, a, b, "Prompting"),
                )
            }))
            .children(events.iter().map(|e| {
                let n = view.data.clone();
                let e2 = e.clone();
                bind(
                    div()
                        .id(gpui::ElementId::Name(
                            format!("tick-{}-{}", e.task_id, e.at).into(),
                        ))
                        .absolute()
                        .top(px(20.))
                        .left(relative(x(e.at)))
                        .ml(px(-1.))
                        .w(px(2.))
                        .h(px(8.))
                        .rounded_full()
                        .bg(alpha(theme::fg(), 0.7)),
                    tip,
                    move || {
                        let key = n
                            .named
                            .tasks
                            .get(&e2.task_id)
                            .map_or(String::new(), |t| t.key.clone());
                        div()
                            .child(
                                div()
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text(format!(
                                        "{} · ",
                                        chart::clock(e2.at)
                                    )))
                                    .child(
                                        div()
                                            .font_family(theme::MONO)
                                            .child(huntaway_a11y::text(key)),
                                    )
                                    .flex(),
                            )
                            .child(div().mt(px(2.)).line_clamp(4).child(
                                if e2.kind == super::model::EventKind::Prompt {
                                    e2.text.clone()
                                } else {
                                    e2.kind.label().to_string()
                                },
                            ))
                            .into_any_element()
                    },
                )
            })),
    );
    let agents = div().flex().child(label_col("Agents", 2.)).child(
        div()
            .relative()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(hour_lines(&hours, start_h, span))
            .when(run_lanes.is_empty(), |d| d.child(div().h(px(12.))))
            .children(run_lanes.iter().enumerate().map(|(n, lane)| {
                div().relative().h(px(12.)).children(lane.iter().map(|s| {
                    let (id, a, b, running) = (s.task_id.clone(), s.start, s.end, s.running);
                    let data = view.data.clone();
                    bind(
                        block(
                            x(s.start),
                            w(s.start, s.end),
                            0.,
                            12.,
                            3.,
                            alpha(hex(named.color_of(&s.task_id)), 0.6),
                        )
                        .id(gpui::ElementId::Name(
                            format!("run-{n}-{}", s.start()).into(),
                        )),
                        tip,
                        move || {
                            span_tip(
                                &data.named,
                                &id,
                                a,
                                b,
                                if running {
                                    "Agent running"
                                } else {
                                    "Agent ran"
                                },
                            )
                        },
                    )
                }))
            })),
    );
    frame()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(hour_row)
                .child(you)
                .child(agents),
        )
        .child(legend(
            named,
            &shown,
            Some(
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("Ticks mark prompts"))
                    .into_any_element(),
            ),
        ))
        .into_any_element()
}

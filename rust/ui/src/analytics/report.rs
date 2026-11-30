//! The Report tab (analytics/Report.tsx): tiles, active time per day (or the day's timeline), the task table, the
//! prompt log.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::*, px,
};
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};
use indexmap::IndexMap;

use super::Analytics;
use super::chart::{self, Tip, bind, empty, frame, heading, hex, legend, swatch, tile, tiles};
use super::model::{
    AEvent, EventKind, HOUR, Named, TaskTotals, View, day_key, days_between, hm, js_round,
    split_by_day,
};
use super::timeline::day_timeline;
use crate::parts::text;

pub(super) fn report(
    page: &mut Analytics,
    view: &View,
    window: &mut Window,
    cx: &mut Context<Analytics>,
) -> Vec<AnyElement> {
    let days = js_round((view.to - view.from) as f64 / (24 * HOUR) as f64) as i64;
    let chart = if days <= 1 {
        day_timeline(view, view.from, &page.tip, cx)
    } else {
        daily_chart(view, &page.tip, page.now(cx))
    };
    vec![
        report_tiles(view, window).into_any_element(),
        div()
            .child(
                heading(if days <= 1 {
                    "Timeline"
                } else {
                    "Active time per day"
                })
                .mb(px(8.)),
            )
            .child(chart)
            .into_any_element(),
        task_table(page, view, "tasks", cx),
        prompt_log(page, &view.events, &view.data.named, false, cx),
    ]
}

fn report_tiles(view: &View, window: &Window) -> Div {
    let active: i64 = view.spans.iter().map(|s| s.end - s.start).sum();
    let agent: i64 = view.runs.iter().map(|s| s.end - s.start).sum();
    let tasks = view
        .totals
        .values()
        .filter(|t| t.prompts > 0 || t.active > 0)
        .count();
    let days: HashSet<String> = view
        .spans
        .iter()
        .flat_map(split_by_day)
        .map(|s| day_key(s.start))
        .collect();
    let typed = view
        .events
        .iter()
        .filter(|e| e.kind == EventKind::Prompt)
        .count();
    let n = days.len();
    let runs = view.runs.len();
    tiles(
        window,
        vec![
            tile(
                "Active time",
                hm(active),
                if n > 0 {
                    format!("over {n} day{}", if n == 1 { "" } else { "s" })
                } else {
                    "no activity".into()
                },
                true,
            ),
            tile(
                "Prompts",
                view.events.len().to_string(),
                format!("{typed} typed"),
                false,
            ),
            tile("Tasks", tasks.to_string(), "prompted or worked on", false),
            tile(
                "Agent time",
                hm(agent),
                format!("{runs} run{}", if runs == 1 { "" } else { "s" }),
                false,
            ),
        ],
    )
}

/// Ticks for a 0..max hours axis: at most four, on a readable step.
fn hour_ticks(max_ms: i64) -> (f64, Vec<f64>) {
    let max_h = (max_ms as f64 / HOUR as f64).max(1.);
    let step = [0.5, 1., 2., 3., 4., 6., 8., 12.]
        .into_iter()
        .find(|s| max_h / s <= 4.)
        .unwrap_or(12.);
    let top = (max_h / step).ceil() * step;
    let mut ticks = vec![];
    let mut h = 0.;
    while h <= top + 1e-9 {
        ticks.push(h);
        h += step;
    }
    (top * HOUR as f64, ticks)
}

/// The chart's height (`h-52`) and the axis's width (`pl-9`).
const CHART_H: f32 = 208.;
const AXIS: f32 = 36.;

/// A chart's grid lines and their labels (`left`: the axis's width, `label_w` the labels'), at fractions of its height.
pub(super) fn grid_lines(lines: Vec<(f32, String)>, left: f32, label_w: f32) -> Vec<AnyElement> {
    lines
        .into_iter()
        .map(|(frac, label)| {
            div()
                .absolute()
                .left(px(left))
                .right_0()
                .bottom(gpui::relative(frac))
                .h(px(0.))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .h(px(1.))
                        .bg(theme::white(0.06)),
                )
                .child(
                    text(10.5, 15.75)
                        .absolute()
                        .top(px(-8.))
                        .left(px(-left))
                        .w(px(label_w))
                        .text_right()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(label)),
                )
                .into_any_element()
        })
        .collect()
}

/// One column of a stacked bar chart: `segs` (height in px, colour) from the bottom up, 2px apart, the top one's corners
/// rounded (`flex-col-reverse gap-[2px]`, each `calc(x% - 2px)` tall, at least 2px).
pub(super) fn stacked_column(id: ElementId, segs: &[(f32, gpui::Hsla)]) -> gpui::Stateful<Div> {
    let mut bottom = 0.;
    let n = segs.len();
    let mut col = div()
        .id(id)
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .rounded(px(2.))
        .hover(|s| s.bg(chart::bar_hover()));
    for (j, &(h, color)) in segs.iter().enumerate() {
        let h = (h - 2.).max(2.);
        col = col.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(bottom))
                .h(px(h))
                .bg(color)
                .when(j == n - 1, |d| d.rounded_t(px(4.))),
        );
        bottom += h + 2.;
    }
    col
}

/// A tooltip's rows of what makes up a day (`DailyChart`'s): its date, each part with its swatch, and the total.
pub(super) fn day_tip(
    day: i64,
    parts: &[(gpui::Hsla, String, String)],
    total: &str,
    none: &str,
) -> AnyElement {
    div()
        .child(div().mb(px(4.)).child(chart::weekday_day_month(day)))
        .when(parts.is_empty(), |d| {
            d.child(
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(none.to_string())),
            )
        })
        .children(parts.iter().map(|(c, name, v)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(swatch(*c))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(name.clone())),
                )
                .child(div().pl(px(12.)).child(huntaway_a11y::text(v.clone())))
        }))
        .when(parts.len() > 1, |d| {
            d.child(
                div()
                    .mt(px(4.))
                    .border_t_1()
                    .border_color(theme::line())
                    .pt(px(4.))
                    .text_right()
                    .child(huntaway_a11y::text(total.to_string())),
            )
        })
        .into_any_element()
}

fn daily_chart(view: &View, tip: &Entity<Tip>, now: i64) -> AnyElement {
    let named = &view.data.named;
    let days = days_between(view.from, view.to);
    let mut per_day: IndexMap<String, IndexMap<String, i64>> = IndexMap::new();
    for s in view.spans.iter().flat_map(split_by_day) {
        let pid = named.project_of(&s.task_id).id;
        *per_day
            .entry(day_key(s.start))
            .or_default()
            .entry(pid)
            .or_default() += s.end - s.start;
    }
    let totals: Vec<i64> = days
        .iter()
        .map(|d| per_day.get(&day_key(*d)).map_or(0, |m| m.values().sum()))
        .collect();
    let (top, ticks) = hour_ticks(totals.iter().copied().max().unwrap_or(0).max(0));
    let shown: Vec<String> = named
        .projects
        .keys()
        .filter(|p| {
            days.iter().any(|d| {
                per_day
                    .get(&day_key(*d))
                    .is_some_and(|m| m.contains_key(*p))
            })
        })
        .cloned()
        .collect();
    let today = day_key(now);
    let lines = ticks
        .iter()
        .map(|h| ((h * HOUR as f64 / top) as f32, format!("{h}h")))
        .collect();
    let columns = days.iter().enumerate().map(|(i, &d)| {
        let m = per_day.get(&day_key(d)).cloned().unwrap_or_default();
        let segs: Vec<(String, i64)> = named
            .projects
            .keys()
            .filter(|p| m.contains_key(*p))
            .map(|p| (p.clone(), m[p]))
            .collect();
        let bars: Vec<(f32, gpui::Hsla)> = segs
            .iter()
            .map(|(p, ms)| {
                (
                    (*ms as f64 * CHART_H as f64 / top) as f32,
                    hex(named.projects[p].color).into(),
                )
            })
            .collect();
        let parts: Vec<(gpui::Hsla, String, String)> = segs
            .iter()
            .map(|(p, ms)| {
                let pr = &named.projects[p];
                (hex(pr.color).into(), pr.name.clone(), hm(*ms))
            })
            .collect();
        let total = hm(totals[i]);
        bind(
            stacked_column(ElementId::Name(format!("day-{d}").into()), &bars),
            tip,
            move || day_tip(d, &parts, &total, "No activity"),
        )
    });
    frame()
        .child(
            div()
                .relative()
                .h(px(CHART_H))
                .pl(px(AXIS))
                .children(grid_lines(lines, AXIS, 28.))
                .child(
                    div()
                        .relative()
                        .flex()
                        .h_full()
                        .items_end()
                        .gap(px(2.))
                        .children(columns),
                ),
        )
        .child(chart::day_labels(&days, AXIS, Some(&today)))
        .when(!shown.is_empty(), |d| d.child(legend(named, &shown, None)))
        .into_any_element()
}

/// Chromium's rows: each starts where the one before ended, its edges snapped to whole pixels.
pub(super) struct Rows(f32);

impl Rows {
    pub(super) fn new() -> Self {
        Rows(0.)
    }
    /// The next row's height on screen, for one `h` tall.
    pub(super) fn next(&mut self, h: f32) -> f32 {
        let top = (self.0 + 0.001).round();
        self.0 += h;
        (self.0 + 0.001).round() - top
    }
}

/// `when`: "Nov 21, 9:05 AM", or nothing.
fn when(t: Option<i64>) -> String {
    t.map(chart::day_month_time).unwrap_or_default()
}

/// A table's cell: `px-3`, `w` wide (none: the rest), right-aligned or not.
pub(super) fn cell(w: Option<f32>, right: bool) -> Div {
    let d = div().px(px(12.)).flex().items_center().overflow_hidden();
    let d = match w {
        Some(w) => d.w(px(w)).flex_none(),
        None => d.flex_1().min_w_0(),
    };
    if right { d.justify_end() } else { d }
}

pub(super) fn task_table(
    page: &Analytics,
    view: &View,
    id: &str,
    cx: &mut Context<Analytics>,
) -> AnyElement {
    let named = &view.data.named;
    struct Group {
        project: super::model::AProject,
        rows: Vec<TaskTotals>,
        active: i64,
        agent: i64,
        prompts: usize,
    }
    let mut groups: IndexMap<String, Group> = IndexMap::new();
    for t in view.totals.values() {
        let p = named.project_of(&t.task_id);
        let g = groups.entry(p.id.clone()).or_insert_with(|| Group {
            project: p,
            rows: vec![],
            active: 0,
            agent: 0,
            prompts: 0,
        });
        g.rows.push(t.clone());
        g.active += t.active;
        g.agent += t.agent;
        g.prompts += t.prompts;
    }
    let mut sorted: Vec<Group> = groups.into_values().collect();
    sorted.sort_by(|x, y| y.active.cmp(&x.active).then(y.agent.cmp(&x.agent)));
    let section = div().child(heading("By project and task").mb(px(8.)));
    if sorted.is_empty() {
        return section
            .child(empty("No prompts or agent runs in this range", 24.))
            .into_any_element();
    }
    let total = sorted.iter().fold((0, 0, 0), |n, g| {
        (n.0 + g.active, n.1 + g.agent, n.2 + g.prompts)
    });
    let wide = true; // `lg:table-cell`: the page is at least 1024px wide where the table is compared.
    let mut rows = Rows::new();
    let this = cx.entity().downgrade();
    let head = {
        let h = rows.next(33.25);
        div()
            .flex()
            .h(px(h))
            .bg(theme::panel())
            .text_size(px(11.5))
            .line_height(px(17.25))
            .text_color(theme::faint())
            .child(cell(None, false).child(huntaway_a11y::text("Task")))
            .child(cell(Some(80.), true).child(huntaway_a11y::text("Prompts")))
            .child(cell(Some(96.), true).child(huntaway_a11y::text("Active")))
            .child(cell(Some(96.), true).child(huntaway_a11y::text("Agent")))
            .when(wide, |d| {
                d.child(cell(Some(144.), false).child(huntaway_a11y::text("First prompt")))
                    .child(cell(Some(144.), false).child(huntaway_a11y::text("Last prompt")))
            })
    };
    let mut body: Vec<AnyElement> = vec![];
    for g in &sorted {
        let collapsed = page.collapsed.contains(&format!("{id}:{}", g.project.id));
        let h = rows.next(35.75);
        let key = format!("{id}:{}", g.project.id);
        let t = this.clone();
        let n = g.rows.len();
        body.push(
            div()
                .id(ElementId::Name(
                    format!("{id}-group-{}", g.project.id).into(),
                ))
                .flex()
                .h(px(h))
                .border_t_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.6))
                .hover(|s| s.bg(theme::raised()))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let k = key.clone();
                    let _ = t.update(cx, |p, cx| {
                        if !p.collapsed.remove(&k) {
                            p.collapsed.insert(k);
                        }
                        cx.notify();
                    });
                })
                .child(
                    cell(None, false)
                        .gap(px(8.))
                        .child(div().flex_none().child(icon(
                            if collapsed {
                                Icon::ChevronRight
                            } else {
                                Icon::ChevronDown
                            },
                            13.,
                            theme::faint(),
                        )))
                        .child(swatch(hex(g.project.color)))
                        .child(
                            div()
                                .flex_none()
                                .child(huntaway_a11y::text(g.project.name.clone())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.5))
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(format!(
                                    "{n} {}",
                                    if n == 1 { "thread" } else { "threads" }
                                ))),
                        ),
                )
                .child(cell(Some(80.), true).child(huntaway_a11y::text(g.prompts.to_string())))
                .child(cell(Some(96.), true).child(hm(g.active)))
                .child(
                    cell(Some(96.), true)
                        .text_color(theme::muted())
                        .child(hm(g.agent)),
                )
                .when(wide, |d| d.child(div().w(px(288.)).flex_none()))
                .into_any_element(),
        );
        if collapsed {
            continue;
        }
        let mut list = g.rows.clone();
        list.sort_by(|x, y| y.active.cmp(&x.active).then(y.agent.cmp(&x.agent)));
        for r in list {
            let t = named.tasks.get(&r.task_id).cloned();
            let h = rows.next(31.75);
            let label = t.as_ref().map_or(String::new(), |t| {
                if t.kind == "scratch" {
                    "chat".into()
                } else {
                    t.key.clone()
                }
            });
            let title = match &t {
                Some(t) if !t.title.is_empty() => t.title.clone(),
                Some(_) => "Untitled".into(),
                None => "Deleted task".into(),
            };
            let open = this.clone();
            let task_id = t.as_ref().map(|t| t.id.clone());
            body.push(
                div()
                    .id(ElementId::Name(format!("{id}-task-{}", r.task_id).into()))
                    .flex()
                    .h(px(h))
                    .border_t_1()
                    .border_color(theme::line())
                    .bg(alpha(theme::bg(), 0.4))
                    .when(task_id.is_some(), |d| {
                        d.cursor_pointer().hover(|s| s.bg(theme::raised()))
                    })
                    .on_click(move |_, _, cx| {
                        if let Some(id) = &task_id {
                            let _ = open.update(cx, |p, cx| p.open_task(id, cx));
                        }
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .pl(px(36.))
                            .pr(px(12.))
                            .child(
                                div()
                                    .flex_none()
                                    .mr(px(8.))
                                    .font_family(theme::MONO)
                                    .text_size(px(11.5))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(label)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .when(t.is_none(), |d| d.text_color(theme::faint()).italic())
                                    .child(huntaway_a11y::text(title)),
                            ),
                    )
                    .child(cell(Some(80.), true).text_color(theme::muted()).child(
                        if r.prompts > 0 {
                            r.prompts.to_string()
                        } else {
                            String::new()
                        },
                    ))
                    .child(cell(Some(96.), true).child(if r.active > 0 {
                        hm(r.active)
                    } else {
                        String::new()
                    }))
                    .child(
                        cell(Some(96.), true)
                            .text_color(theme::muted())
                            .child(if r.agent > 0 {
                                hm(r.agent)
                            } else {
                                String::new()
                            }),
                    )
                    .when(wide, |d| {
                        d.child(
                            cell(Some(144.), false)
                                .text_color(theme::faint())
                                .child(when(r.first)),
                        )
                        .child(
                            cell(Some(144.), false)
                                .text_color(theme::faint())
                                .child(when(r.last)),
                        )
                    })
                    .into_any_element(),
            );
        }
    }
    let h = rows.next(35.75);
    body.push(
        div()
            .flex()
            .h(px(h))
            .border_t_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .child(cell(None, false).child(huntaway_a11y::text("Total")))
            .child(cell(Some(80.), true).child(total.2.to_string()))
            .child(cell(Some(96.), true).child(hm(total.0)))
            .child(cell(Some(96.), true).child(hm(total.1)))
            .when(wide, |d| d.child(div().w(px(288.)).flex_none()))
            .into_any_element(),
    );
    section
        .child(
            div()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .text_size(px(12.5))
                .line_height(px(18.75))
                .child(head)
                .children(body),
        )
        .into_any_element()
}

/// The prompt log (`PromptLog`): folded until opened (`open` for a day's, which starts open), the newest first, a
/// hundred until "Show all".
pub(super) fn prompt_log(
    page: &Analytics,
    events: &[AEvent],
    named: &Named,
    day: bool,
    cx: &mut Context<Analytics>,
) -> AnyElement {
    let open = day || page.log_open;
    let all = if day { page.day_log_all } else { page.log_all };
    let this = cx.entity().downgrade();
    let title = if day { "Prompts" } else { "Prompt log" };
    let toggle = {
        let t = this.clone();
        div()
            .id(if day { "day-log-toggle" } else { "log-toggle" })
            // Folded, its margin collapses into the gap after the section in Chromium: none here.
            .when(open, |d| d.mb(px(8.)))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(13.))
            .line_height(px(19.5))
            .when(!day, |d| {
                d.on_click(move |_, _, cx| {
                    let _ = t.update(cx, |p, cx| {
                        p.log_open = !p.log_open;
                        cx.notify();
                    });
                })
            })
            .child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                13.,
                theme::faint(),
            ))
            .child(huntaway_a11y::text(title))
            .child(
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!("· {}", events.len()))),
            )
    };
    let mut section = div().child(toggle);
    if !open {
        return section.into_any_element();
    }
    if events.is_empty() {
        return section.child(empty("No prompts", 20.)).into_any_element();
    }
    let list: Vec<&AEvent> = events.iter().rev().collect();
    let shown: Vec<&AEvent> = if all {
        list.clone()
    } else {
        list.iter().take(100).copied().collect()
    };
    let multi_day = day_key(events[0].at) != day_key(events[events.len() - 1].at);
    let mut items: Vec<AnyElement> = vec![];
    for (i, e) in shown.iter().enumerate() {
        let t = named.tasks.get(&e.task_id).cloned();
        let open_t = this.clone();
        let task_id = t.as_ref().map(|t| t.id.clone());
        items.push(
            div()
                .id(ElementId::Name(format!("log-{i}-{}", e.at).into()))
                .when(i > 0, |d| d.border_t_1().border_color(theme::line()))
                .flex()
                .items_start()
                .gap(px(12.))
                .bg(alpha(theme::panel(), 0.6))
                .hover(|s| s.bg(theme::raised()))
                .px(px(12.))
                .py(px(8.))
                .on_click(move |_, _, cx| {
                    if let Some(id) = &task_id {
                        let _ = open_t.update(cx, |p, cx| p.open_task(id, cx));
                    }
                })
                .child(
                    text(11.5, 17.25)
                        .w(px(112.))
                        .flex_none()
                        .pt(px(1.))
                        .text_color(theme::faint())
                        .child(if multi_day {
                            chart::day_month_time(e.at)
                        } else {
                            chart::clock(e.at)
                        }),
                )
                .child(swatch(hex(named.color_of(&e.task_id))).mt(px(4.)))
                .child(
                    text(11.5, 17.25)
                        .w(px(96.))
                        .flex_none()
                        .truncate()
                        .pt(px(1.))
                        .font_family(theme::MONO)
                        .text_color(theme::faint())
                        .child(t.as_ref().map_or(String::new(), |t| {
                            if t.kind == "scratch" {
                                "chat".into()
                            } else {
                                t.key.clone()
                            }
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            text(12.5, 18.75).truncate().child(
                                t.as_ref().map_or_else(
                                    || "Deleted task".to_string(),
                                    |t| t.title.clone(),
                                ),
                            ),
                        )
                        .child(
                            text(12., 18.)
                                .line_clamp(2)
                                .when(e.kind == EventKind::Prompt, |d| {
                                    d.text_color(theme::muted())
                                })
                                .when(e.kind != EventKind::Prompt, |d| {
                                    d.text_color(theme::faint()).italic()
                                })
                                .child(if e.kind == EventKind::Prompt {
                                    e.text.clone()
                                } else {
                                    e.kind.label().to_string()
                                }),
                        ),
                )
                .into_any_element(),
        );
    }
    if !all && list.len() > shown.len() {
        let t = this.clone();
        items.push(
            div()
                .id(if day { "day-log-all" } else { "log-all" })
                .border_t_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.6))
                .hover(|s| s.bg(theme::raised()).text_color(theme::fg()))
                .px(px(12.))
                .py(px(8.))
                .text_center()
                .text_size(px(12.))
                .text_color(theme::muted())
                .on_click(move |_, _, cx| {
                    let _ = t.update(cx, |p, cx| {
                        if day {
                            p.day_log_all = true;
                        } else {
                            p.log_all = true;
                        }
                        cx.notify();
                    });
                })
                .child(huntaway_a11y::text(SharedString::from(format!(
                    "Show all {}",
                    list.len()
                ))))
                .into_any_element(),
        );
    }
    section = section.child(
        div()
            .overflow_hidden()
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .children(items),
    );
    section.into_any_element()
}

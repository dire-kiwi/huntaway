//! The Context tab (task/ContextStats.tsx): how big threads' contexts get, and when they're compacted.

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::*, px,
};
use huntaway_widgets::theme::{self, alpha};

use super::chart::{self, Tip, bind, empty, frame, heading, hex, swatch, tile, tiles};
use super::context_data::{
    Bucket, CCompaction, CTurn, CompactSource, ContextData, LIMITS, SOURCES, by_task, histogram,
    limit_rows, percentile, tokens,
};
use super::model::{NEUTRAL, PALETTE, SCRATCH, js_round};
use super::report::{Rows, cell};
use super::{Analytics, segmented};
use crate::parts::text;

fn usd(n: f64) -> String {
    if n >= 100. {
        format!("${}", js_round(n))
    } else {
        format!("${n:.2}")
    }
}
fn pct(n: f64) -> String {
    format!("{}%", js_round(n * 100.))
}
fn value(n: Option<i64>) -> String {
    n.map_or_else(|| "–".to_string(), |n| tokens(n as f64))
}

pub(super) fn context(
    page: &mut Analytics,
    data: &ContextData,
    window: &mut Window,
    cx: &mut Context<Analytics>,
) -> Vec<AnyElement> {
    let project = page.project.clone();
    let keep = |id: &str| {
        project == "all"
            || data
                .named
                .tasks
                .get(id)
                .map_or(SCRATCH, |t| t.project_id.as_str())
                == project
    };
    let turns: Vec<CTurn> = data
        .turns
        .iter()
        .filter(|t| keep(&t.task_id))
        .cloned()
        .collect();
    let compactions: Vec<CCompaction> = data
        .compactions
        .iter()
        .filter(|c| keep(&c.task_id))
        .cloned()
        .collect();
    let mut out = vec![
        context_tiles(&turns, &compactions, window).into_any_element(),
        histogram_section(&turns, &page.tip),
    ];
    if !turns.is_empty() {
        out.push(limits(&turns, &compactions, window));
    }
    out.push(compactions_section(page, data, &compactions, cx));
    if let Some(t) = tasks_section(page, data, &turns, &compactions, cx) {
        out.push(t);
    }
    out
}

fn context_tiles(turns: &[CTurn], compactions: &[CCompaction], window: &Window) -> Div {
    let sizes: Vec<i64> = turns.iter().map(|t| t.tokens).collect();
    let by_source = SOURCES
        .iter()
        .map(|s| {
            format!(
                "{} {}",
                compactions.iter().filter(|c| c.source == *s).count(),
                s.label().to_lowercase()
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let n = turns.len();
    tiles(
        window,
        vec![
            tile(
                "Median context",
                value(percentile(&sizes, 0.5)),
                format!("at the end of {n} turn{}", if n == 1 { "" } else { "s" }),
                false,
            ),
            tile(
                "90th percentile",
                value(percentile(&sizes, 0.9)),
                format!("99th: {}", value(percentile(&sizes, 0.99))),
                false,
            ),
            tile(
                "Largest",
                value(sizes.iter().copied().max()),
                "at a turn's end",
                false,
            ),
            tile(
                "Compactions",
                compactions.len().to_string(),
                by_source,
                false,
            ),
        ],
    )
}

fn bucket_label(b: &Bucket) -> String {
    match b.to {
        None => format!("{}+", tokens(b.from as f64)),
        Some(to) => format!("{}–{}", tokens(b.from as f64), tokens(to as f64)),
    }
}

fn histogram_section(turns: &[CTurn], tip: &Entity<Tip>) -> AnyElement {
    let section = div().child(heading("Context at the end of each turn").mb(px(8.)));
    if turns.is_empty() {
        return section
            .child(empty("No turns recorded in this range", 24.))
            .into_any_element();
    }
    let buckets = histogram(turns);
    let top = buckets.iter().map(|b| b.turns).max().unwrap_or(0).max(1);
    let total = turns.len();
    const H: f32 = 176.;
    let columns = buckets.iter().map(|b| {
        let h = H * b.turns as f32 / top as f32;
        let b2 = b.clone();
        bind(
            div()
                .id(ElementId::Name(format!("bucket-{}", b.from).into()))
                .flex()
                .flex_col()
                .justify_end()
                .h_full()
                .flex_1()
                .min_w_0()
                .rounded(px(2.))
                .hover(|s| s.bg(chart::bar_hover()))
                .when(b.turns > 0, |d| {
                    d.child(
                        text(10.5, 15.75)
                            .mb(px(4.))
                            .text_center()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(b.turns.to_string())),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .rounded_t(px(4.))
                        // The count over it takes its room first: the bar shrinks to what is left (flex-shrink).
                        .h(px(if b.turns > 0 {
                            h.clamp(2., H - 19.75)
                        } else {
                            0.
                        }))
                        .bg(hex(PALETTE[0])),
                ),
            tip,
            move || {
                let b = &b2;
                div()
                    .child(div().child(huntaway_a11y::text(format!("{} tokens", bucket_label(b)))))
                    .child(
                        div()
                            .mt(px(2.))
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!(
                                "{} turn{} · {}",
                                b.turns,
                                if b.turns == 1 { "" } else { "s" },
                                pct(b.turns as f64 / total as f64)
                            ))),
                    )
                    .when(b.cost > 0., |d| {
                        d.child(div().text_color(theme::muted()).child(huntaway_a11y::text(
                            format!("{} spent on them", usd(b.cost)),
                        )))
                    })
                    .into_any_element()
            },
        )
    });
    section
        .child(
            frame()
                .child(
                    div()
                        .flex()
                        .h(px(H))
                        .items_end()
                        .gap(px(2.))
                        .children(columns),
                )
                .child(
                    div()
                        .mt(px(4.))
                        .flex()
                        .gap(px(2.))
                        .border_t_1()
                        .border_color(theme::line())
                        .pt(px(4.))
                        .children(buckets.iter().map(|b| {
                            text(10.5, 15.75)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_center()
                                .text_color(theme::faint())
                                .child(bucket_label(b))
                        })),
                ),
        )
        .into_any_element()
}

/// A table head's cell (`px-3 py-2 font-normal`).
fn th(words: &'static str) -> SharedString {
    SharedString::from(words)
}

/// An auto-layout table's column (`table w-full` without `table-fixed`): as wide as its widest text, and the spare
/// width shared out in proportion to those widths, as Chromium shares it.
fn auto_col(width: f32, right: bool) -> Div {
    let d = div()
        .flex_grow(width)
        .flex_shrink_0()
        .flex_basis(px(width))
        .px(px(12.))
        .flex()
        .items_center()
        .overflow_hidden();
    if right { d.justify_end() } else { d }
}

fn limits(turns: &[CTurn], compactions: &[CCompaction], window: &Window) -> AnyElement {
    let rows = limit_rows(turns, compactions, &LIMITS);
    let costs = turns.iter().any(|t| t.cost.is_some());
    // Each column's cells' texts: the head's at 11.5px, the rest at 12.5px.
    let mut cols: Vec<(SharedString, bool, Vec<String>)> = vec![
        (
            th("Context"),
            false,
            rows.iter()
                .map(|r| format!("{} tokens", tokens(r.limit as f64)))
                .collect(),
        ),
        (
            th("Turns past it"),
            true,
            rows.iter()
                .map(|r| format!("{} · {}", r.turns, pct(r.share)))
                .collect(),
        ),
        (
            th("Tasks"),
            true,
            rows.iter().map(|r| r.tasks.to_string()).collect(),
        ),
    ];
    if costs {
        cols.push((
            th("Cost of turns started past it"),
            true,
            rows.iter()
                .map(|r| format!("{} · {}", usd(r.cost), pct(r.cost_share)))
                .collect(),
        ));
    }
    cols.push((
        th("Compacted past it"),
        true,
        rows.iter().map(|r| r.compactions.to_string()).collect(),
    ));
    let measure = |s: &str, size: f32| {
        f32::from(huntaway_widgets::text::text_width(
            window,
            s,
            theme::SANS,
            size,
            gpui::FontWeight::NORMAL,
        ))
    };
    let widths: Vec<f32> = cols
        .iter()
        .map(|(h, _, cells)| {
            cells
                .iter()
                .map(|c| measure(c, 12.5))
                .fold(measure(h, 11.5), f32::max)
                + 24.
        })
        .collect();
    let mut r = Rows::new();
    let head =
        div()
            .flex()
            .h(px(r.next(33.25)))
            .bg(theme::panel())
            .text_size(px(11.5))
            .line_height(px(17.25))
            .text_color(theme::faint())
            .children(cols.iter().zip(&widths).map(|((h, right, _), w)| {
                auto_col(*w, *right).child(huntaway_a11y::text(h.clone()))
            }));
    let body =
        rows.iter().map(|row| {
            let mut cells: Vec<AnyElement> = vec![];
            let w = |k: usize| widths[k];
            cells.push(
                auto_col(w(0), false)
                    .child(huntaway_a11y::text(format!(
                        "{} tokens",
                        tokens(row.limit as f64)
                    )))
                    .into_any_element(),
            );
            cells.push(
                auto_col(w(1), true)
                    .child(huntaway_a11y::text(row.turns.to_string()))
                    .child(
                        div()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!("\u{a0}· {}", pct(row.share)))),
                    )
                    .into_any_element(),
            );
            cells.push(
                auto_col(w(2), true)
                    .child(huntaway_a11y::text(row.tasks.to_string()))
                    .into_any_element(),
            );
            let mut k = 3;
            if costs {
                cells.push(
                    auto_col(w(3), true)
                        .child(usd(row.cost))
                        .child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                            format!("\u{a0}· {}", pct(row.cost_share)),
                        )))
                        .into_any_element(),
                );
                k = 4;
            }
            cells.push(
                auto_col(w(k), true)
                    .child(huntaway_a11y::text(row.compactions.to_string()))
                    .into_any_element(),
            );
            div()
                .flex()
                .h(px(r.next(31.75)))
                .border_t_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.6))
                .children(cells)
        });
    let body: Vec<Div> = body.collect();
    div()
        .child(heading("If threads were compacted past…").mb(px(8.)))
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

fn task_label(data: &ContextData, task_id: &str) -> Div {
    let t = data.named.tasks.get(task_id);
    let color = data
        .named
        .projects
        .get(t.map_or(SCRATCH, |t| t.project_id.as_str()))
        .or_else(|| data.named.projects.get(SCRATCH))
        .map_or(NEUTRAL, |p| p.color);
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(8.))
        .child(swatch(hex(color)))
        .child(
            div()
                .w(px(80.))
                .flex_none()
                .truncate()
                .font_family(theme::MONO)
                .text_size(px(11.5))
                .text_color(theme::faint())
                .child(t.map_or(String::new(), |t| {
                    if t.kind == "scratch" {
                        "chat".into()
                    } else {
                        t.key.clone()
                    }
                })),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(t.map_or_else(|| "Deleted task".to_string(), |t| t.title.clone())),
        )
}

fn show_all(
    id: &'static str,
    n: usize,
    on: impl Fn(&mut Analytics) + 'static,
    cx: &mut Context<Analytics>,
) -> AnyElement {
    let t = cx.entity().downgrade();
    div()
        .id(id)
        .border_t_1()
        .border_color(theme::line())
        .bg(alpha(theme::panel(), 0.6))
        .hover(|s| s.bg(theme::raised()).text_color(theme::fg()))
        .px(px(12.))
        .py(px(8.))
        .text_center()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(theme::muted())
        .on_click(move |_, _, cx| {
            let _ = t.update(cx, |p, cx| {
                on(p);
                cx.notify();
            });
        })
        .child(huntaway_a11y::text(format!("Show all {n}")))
        .into_any_element()
}

fn compactions_section(
    page: &Analytics,
    data: &ContextData,
    compactions: &[CCompaction],
    cx: &mut Context<Analytics>,
) -> AnyElement {
    let source = page.compaction_source;
    let mut shown: Vec<&CCompaction> = compactions
        .iter()
        .filter(|c| source.is_none_or(|s| c.source == s))
        .collect();
    shown.reverse();
    let list: Vec<&CCompaction> = if page.compactions_all {
        shown.clone()
    } else {
        shown.iter().take(20).copied().collect()
    };
    let this = cx.entity().downgrade();
    let items: Vec<(Option<CompactSource>, SharedString)> = std::iter::once((None, "All".into()))
        .chain(SOURCES.iter().map(|s| (Some(*s), s.label().into())))
        .collect();
    let head = div()
        .mb(px(8.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            text(13., 19.5)
                .flex()
                .child(huntaway_a11y::text("Compactions"))
                .child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!("\u{a0}· {}", shown.len()))),
                ),
        )
        .child(segmented(
            "compaction-source",
            items,
            &source,
            (8., 2.),
            move |s, _, cx| {
                let s = *s;
                let _ = this.update(cx, |p, cx| {
                    p.compaction_source = s;
                    cx.notify();
                });
            },
        ));
    let section = div().child(head);
    if shown.is_empty() {
        return section
            .child(empty("No compactions in this range", 24.))
            .into_any_element();
    }
    let mut r = Rows::new();
    let header = div()
        .flex()
        .h(px(r.next(33.25)))
        .bg(theme::panel())
        .text_size(px(11.5))
        .line_height(px(17.25))
        .text_color(theme::faint())
        .child(cell(Some(144.), false).child(huntaway_a11y::text("When")))
        .child(cell(None, false).child(huntaway_a11y::text("Task")))
        .child(cell(Some(112.), false).child(huntaway_a11y::text("Source")))
        .child(cell(Some(144.), true).child(huntaway_a11y::text("Before → after")))
        .child(cell(Some(80.), true).child(huntaway_a11y::text("Took")));
    let rows: Vec<AnyElement> = list
        .iter()
        .map(|c| {
            let t = this_open(cx, data, &c.task_id);
            div()
                .id(ElementId::Name(
                    format!("compaction-{}-{}", c.task_id, c.at).into(),
                ))
                .flex()
                .h(px(r.next(31.75)))
                .border_t_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.6))
                .hover(|s| s.bg(theme::raised()))
                .cursor_pointer()
                .on_click(t)
                .child(
                    cell(Some(144.), false)
                        .text_color(theme::faint())
                        .child(chart::day_month_time(c.at)),
                )
                .child(cell(None, false).child(task_label(data, &c.task_id)))
                .child(
                    cell(Some(112.), false)
                        .text_color(theme::muted())
                        .child(c.source.label()),
                )
                .child(
                    cell(Some(144.), true)
                        .child(
                            c.tokens
                                .map_or_else(|| "–".to_string(), |n| tokens(n as f64)),
                        )
                        .child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                            format!(
                            "\u{a0}→ {}",
                            c.post_tokens.map_or_else(|| "–".to_string(), |n| tokens(n as f64))
                        ),
                        ))),
                )
                .child(cell(Some(80.), true).text_color(theme::muted()).child(
                    c.duration_ms.map_or(String::new(), |d| {
                        format!("{}s", js_round(d as f64 / 1000.))
                    }),
                ))
                .into_any_element()
        })
        .collect();
    let more = (!page.compactions_all && shown.len() > list.len()).then(|| {
        show_all(
            "compactions-all",
            shown.len(),
            |p| p.compactions_all = true,
            cx,
        )
    });
    section
        .child(
            div()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line())
                .text_size(px(12.5))
                .line_height(px(18.75))
                .child(header)
                .children(rows)
                .children(more),
        )
        .into_any_element()
}

/// Opens a task's page when its row is clicked.
fn this_open(
    cx: &mut Context<Analytics>,
    data: &ContextData,
    task_id: &str,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
    let this = cx.entity().downgrade();
    let id = data.named.tasks.get(task_id).map(|t| t.id.clone());
    move |_, _, cx| {
        if let Some(id) = &id {
            let _ = this.update(cx, |p, cx| p.open_task(id, cx));
        }
    }
}

fn tasks_section(
    page: &Analytics,
    data: &ContextData,
    turns: &[CTurn],
    compactions: &[CCompaction],
    cx: &mut Context<Analytics>,
) -> Option<AnyElement> {
    let rows = by_task(turns, compactions);
    if rows.is_empty() {
        return None;
    }
    let list: Vec<_> = if page.context_tasks_all {
        rows.clone()
    } else {
        rows.iter().take(15).cloned().collect()
    };
    let costs = turns.iter().any(|t| t.cost.is_some());
    let mut r = Rows::new();
    let header = div()
        .flex()
        .h(px(r.next(33.25)))
        .bg(theme::panel())
        .text_size(px(11.5))
        .line_height(px(17.25))
        .text_color(theme::faint())
        .child(cell(None, false).child(huntaway_a11y::text("Task")))
        .child(cell(Some(96.), true).child(huntaway_a11y::text("Peak")))
        .child(cell(Some(96.), true).child(huntaway_a11y::text("Last turn")))
        .child(cell(Some(80.), true).child(huntaway_a11y::text("Turns")))
        .child(cell(Some(112.), true).child(huntaway_a11y::text("Compactions")))
        .when(costs, |d| {
            d.child(cell(Some(96.), true).child(huntaway_a11y::text("Cost")))
        });
    let body: Vec<AnyElement> = list
        .iter()
        .map(|t| {
            let open = this_open(cx, data, &t.task_id);
            div()
                .id(ElementId::Name(format!("ctx-task-{}", t.task_id).into()))
                .flex()
                .h(px(r.next(31.75)))
                .border_t_1()
                .border_color(theme::line())
                .bg(alpha(theme::panel(), 0.6))
                .hover(|s| s.bg(theme::raised()))
                .cursor_pointer()
                .on_click(open)
                .child(cell(None, false).child(task_label(data, &t.task_id)))
                .child(cell(Some(96.), true).child(tokens(t.peak as f64)))
                .child(
                    cell(Some(96.), true)
                        .text_color(theme::muted())
                        .child(t.last.map_or(String::new(), |n| tokens(n as f64))),
                )
                .child(
                    cell(Some(80.), true)
                        .text_color(theme::muted())
                        .child(if t.turns > 0 {
                            t.turns.to_string()
                        } else {
                            String::new()
                        }),
                )
                .child(cell(Some(112.), true).text_color(theme::muted()).child(
                    if t.compactions > 0 {
                        t.compactions.to_string()
                    } else {
                        String::new()
                    },
                ))
                .when(costs, |d| {
                    d.child(cell(Some(96.), true).text_color(theme::muted()).child(
                        if t.cost != 0. {
                            usd(t.cost)
                        } else {
                            String::new()
                        },
                    ))
                })
                .into_any_element()
        })
        .collect();
    let more = (!page.context_tasks_all && rows.len() > list.len()).then(|| {
        show_all(
            "context-tasks-all",
            rows.len(),
            |p| p.context_tasks_all = true,
            cx,
        )
    });
    Some(
        div()
            .child(heading("Largest contexts by task").mb(px(8.)))
            .child(
                div()
                    .overflow_hidden()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .text_size(px(12.5))
                    .line_height(px(18.75))
                    .child(header)
                    .children(body)
                    .children(more),
            )
            .into_any_element(),
    )
}

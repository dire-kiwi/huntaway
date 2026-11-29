//! The Tokens tab (settings/TokenStats.tsx): where agents' tokens go, on which models, and what reviews find.
//!
//! The page makes one [`TokenStats`] (`TokenStats::new(app, tip, cx)`: the page's state, to open a task, and the
//! page's [`Tip`] for the charts' tooltips) and gives it the tab's data on each draw with [`TokenStats::set_data`]
//! (`None` until the first read; the last data while a new one is read; `project` is the project filter: "all", a
//! project's id, or `model::SCRATCH`). It draws everything under the filter row (TokenStats' fragment, as one column
//! with `gap 24px`); the page draws the notes paragraph after it.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, ElementId, Entity, Hsla, IntoElement, ParentElement, Render, Styled,
    Window, div, prelude::*, px,
};
use huntaway_client::route::Route;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};

use super::chart::{self, Tip, bind, empty, frame, heading, hex, swatch, tile, tiles};
use super::model::{NEUTRAL, PALETTE, SCRATCH, days_between, js_round, start_of_day};
use super::report::{Rows, day_tip, grid_lines, stacked_column};
use super::segmented;
use super::tokens_data::{
    IssueCell, Metric, POOR_HIT, PURPOSES, Purpose, ReviewSummary, TaskUsage, TokenData, Totals,
    UReview, URow, add_totals, all_tokens, by_day, by_implementer, by_reviewer, by_task,
    codex_writes, effort_label, fed_tokens, format, group_by, hit_rate, issues_by_model_and_effort,
    js_number, owner_of, poor_hit, purpose_of, reviews_by_task, row_tokens, runtime_name,
    summarise, ticks, tokens, total, usd, value, zero,
};
use crate::app::AppState;
use huntaway_a11y::{A11yExt as _, Node, Role};

/// `POOR_HINT`: what a low cache hit rate is.
fn poor_hint() -> String {
    format!(
        "Under {}% of {}+ input tokens read from the cache: it was written (or missed) more than read, as when a session's cache expired or its prompt changed",
        js_round(POOR_HIT * 100.),
        tokens(super::tokens_data::POOR_HIT_MIN as f64)
    )
}
use crate::parts::text;

/// Each purpose keeps its colour whatever is shown.
fn color(p: Purpose) -> Hsla {
    hex(PALETTE.get(p.index()).copied().unwrap_or(NEUTRAL)).into()
}

fn pct(n: f64, of: f64) -> String {
    if of != 0. {
        format!("{}%", js_round(n * 100. / of))
    } else {
        "–".into()
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn plural_s(n: usize, one: &str) -> String {
    plural(n, one, &format!("{one}s"))
}

/// "3 runs", "2 calls" (for titles and window restarts), or both.
fn uses(t: &Totals) -> String {
    let mut parts = vec![];
    if t.runs > 0 || t.calls == 0 {
        parts.push(plural_s(t.runs, "run"));
    }
    if t.calls > 0 {
        parts.push(plural_s(t.calls, "call"));
    }
    parts.join(" and ")
}

pub struct TokenStats {
    pub app: Entity<AppState>,
    pub tip: Entity<Tip>,
    data: Option<Rc<TokenData>>,
    project: String,
    metric: Metric,
    all_tasks: bool,
}

impl TokenStats {
    pub fn new(app: Entity<AppState>, tip: Entity<Tip>, _cx: &mut Context<Self>) -> Self {
        Self {
            app,
            tip,
            data: None,
            project: "all".into(),
            metric: Metric::Tokens,
            all_tasks: false,
        }
    }

    pub fn set_data(
        &mut self,
        data: Option<Rc<TokenData>>,
        project: String,
        cx: &mut Context<Self>,
    ) {
        let same = self.project == project
            && match (&self.data, &data) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
        if !same {
            self.data = data;
            self.project = project;
            cx.notify();
        }
    }
}

impl Render for TokenStats {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(data) = self.data.clone() else {
            return div().into_any_element();
        };
        let metric = self.metric;
        let project = self.project.clone();
        let project_of = |thread: &str| -> String {
            data.named
                .tasks
                .get(owner_of(&data, thread))
                .map_or(SCRATCH.to_string(), |t| t.project_id.clone())
        };
        // Window restarts are in no project.
        let keep = |thread: Option<&str>| {
            project == "all" || thread.is_some_and(|t| project_of(t) == project)
        };
        let rows: Vec<URow> = data
            .rows
            .iter()
            .filter(|r| keep(r.thread_id.as_deref()))
            .cloned()
            .collect();
        let scoped = TokenData {
            rows: rows.clone(),
            reviews: data
                .reviews
                .iter()
                .filter(|r| keep(Some(&r.task_id)))
                .cloned()
                .collect(),
            ..(*data).clone()
        };
        let this = cx.entity().downgrade();
        let measures = segmented(
            "token-metric",
            vec![
                (Metric::Tokens, Metric::Tokens.label().into()),
                (Metric::Output, Metric::Output.label().into()),
                (Metric::Cost, Metric::Cost.label().into()),
            ],
            &metric,
            (8., 2.),
            move |m, _, cx| {
                let m = *m;
                let _ = this.update(cx, |t, cx| {
                    t.metric = m;
                    cx.notify();
                });
            },
        );
        let pending = data.pending as usize;
        let head =
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    text(12., 18.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Measure")),
                )
                .child(measures)
                .when(pending > 0, |d| {
                    d.child(text(11.5, 17.25).text_color(theme::faint()).child(
                        huntaway_a11y::text(format!(
                            "{} still being counted",
                            plural(pending, "finished run is", "finished runs are")
                        )),
                    ))
                });
        let mut out: Vec<AnyElement> = vec![
            head.into_any_element(),
            token_tiles(&rows, window).into_any_element(),
            daily_chart(&scoped, metric, &self.tip),
        ];
        if let Some(c) = cache(&scoped, window, &self.tip) {
            out.push(c);
        }
        out.push(
            two_columns(window, by_purpose(&scoped, metric), by_model(&rows, metric))
                .into_any_element(),
        );
        if let Some(t) = tasks(self, &scoped, metric, cx) {
            out.push(t);
        }
        out.push(reviews(&scoped, window));
        div()
            .flex()
            .flex_col()
            .gap(px(24.))
            .children(out)
            .into_any_element()
    }
}

/// `grid gap-6 lg:grid-cols-2`: side by side from 1024px.
fn two_columns(window: &Window, a: AnyElement, b: AnyElement) -> Div {
    if f32::from(window.viewport_size().width) >= 1024. {
        div()
            .flex()
            .gap(px(24.))
            .child(div().flex_1().min_w_0().child(a))
            .child(div().flex_1().min_w_0().child(b))
    } else {
        div().flex().flex_col().gap(px(24.)).child(a).child(b)
    }
}

fn token_tiles(rows: &[URow], window: &Window) -> Div {
    let t = (!rows.is_empty()).then(|| total(rows));
    // Codex and ACP agents don't say what a run cost.
    let others: Vec<&URow> = rows
        .iter()
        .filter(|r| r.runtime == "codex" || r.runtime == "acp")
        .collect();
    let other_tokens: i64 = others.iter().map(|r| row_tokens(r)).sum();
    let mut names: Vec<&str> = vec![];
    for r in &others {
        let n = runtime_name(&r.runtime);
        if !names.contains(&n) {
            names.push(n);
        }
    }
    let models: HashSet<&str> = rows.iter().map(|r| r.model.as_str()).collect();
    let calls = t.as_ref().map_or(0, |t| t.calls);
    tiles(
        window,
        vec![
            tile(
                "All tokens",
                tokens(t.as_ref().map_or(0., |t| all_tokens(t) as f64)),
                t.as_ref().map_or("none counted".to_string(), |t| {
                    format!("{} of them cache reads", tokens(t.cache_read as f64))
                }),
                false,
            ),
            tile(
                "Output tokens",
                tokens(t.as_ref().map_or(0., |t| t.output as f64)),
                t.as_ref().map_or("–".to_string(), |t| {
                    format!(
                        "{} input and cache writes",
                        tokens((t.input + t.cache_write) as f64)
                    )
                }),
                false,
            ),
            tile(
                "Cost",
                usd(t.as_ref().map_or(0., |t| t.cost)),
                if others.is_empty() {
                    "as Claude Code reports it".to_string()
                } else {
                    format!(
                        "Claude's; {} used {} tokens",
                        names.join(" and "),
                        tokens(other_tokens as f64)
                    )
                },
                false,
            ),
            tile(
                "Runs",
                t.as_ref().map_or(0, |t| t.runs).to_string(),
                format!(
                    "on {}{}",
                    plural_s(models.len(), "model"),
                    if calls > 0 {
                        format!(", and {}", plural_s(calls, "title or window call"))
                    } else {
                        String::new()
                    }
                ),
                false,
            ),
        ],
    )
}

/// The range's days, from the start of its first.
fn days_of(data: &TokenData) -> Vec<i64> {
    days_between(start_of_day(data.from), data.to)
}

/// The chart's height (`h-52`) and the axis's width (`pl-12`).
const CHART_H: f32 = 208.;
const AXIS: f32 = 48.;

fn daily_chart(data: &TokenData, metric: Metric, tip: &Entity<Tip>) -> AnyElement {
    let days = days_of(data);
    let per_day = by_day(data, &data.rows, &days);
    let totals: Vec<f64> = per_day
        .iter()
        .map(|(_, parts)| parts.iter().map(|t| value(t, metric)).sum())
        .collect();
    let max = totals.iter().copied().fold(0., f64::max);
    let section = div().child(heading(format!("{} by day", metric.label())).mb(px(8.)));
    if max == 0. {
        return section
            .child(empty("Nothing counted in this range", 24.))
            .into_any_element();
    }
    let (top, lines) = ticks(max);
    let shown: Vec<Purpose> = PURPOSES
        .into_iter()
        .filter(|p| {
            per_day
                .iter()
                .any(|(_, d)| value(&d[p.index()], metric) > 0.)
        })
        .collect();
    let lines = lines
        .iter()
        .map(|v| {
            (
                (v / top) as f32,
                if metric == Metric::Cost {
                    format!("${}", js_number(*v))
                } else {
                    tokens(*v)
                },
            )
        })
        .collect();
    let columns = per_day.iter().enumerate().map(|(i, (day, parts))| {
        let segs: Vec<(Purpose, f64)> = PURPOSES
            .into_iter()
            .map(|p| (p, value(&parts[p.index()], metric)))
            .filter(|s| s.1 > 0.)
            .collect();
        let bars: Vec<(f32, Hsla)> = segs
            .iter()
            .map(|(p, v)| ((v * CHART_H as f64 / top) as f32, color(*p)))
            .collect();
        let tip_parts: Vec<(Hsla, String, String)> = segs
            .iter()
            .map(|(p, v)| (color(*p), p.label().to_string(), format(*v, metric)))
            .collect();
        let total = format(totals[i], metric);
        let day = *day;
        bind(
            stacked_column(ElementId::Name(format!("tokens-day-{day}").into()), &bars),
            tip,
            move || day_tip(day, &tip_parts, &total, "Nothing"),
        )
    });
    section
        .child(
            frame()
                .child(
                    div()
                        .relative()
                        .h(px(CHART_H))
                        .pl(px(AXIS))
                        .children(grid_lines(lines, AXIS, 40.))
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
                .child(chart::day_labels(&days, AXIS, None))
                .child(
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
                        .children(shown.into_iter().map(|p| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(swatch(color(p)))
                                .child(p.label())
                        })),
                ),
        )
        .into_any_element()
}

// ---- prompt cache ------------------------------------------------------------------------------------------------

fn rate(t: &Totals) -> String {
    hit_rate(t).map_or("–".to_string(), |h| format!("{}%", js_round(h * 100.)))
}

/// Which cache the writes went to: the 1-hour or the 5-minute one, where runs said.
fn write_split(t: &Totals) -> String {
    let mut parts = vec![];
    if t.cache_write_1h != 0 || t.cache_write_5m != 0 {
        parts.push(format!("1h {}", tokens(t.cache_write_1h as f64)));
        parts.push(format!("5m {}", tokens(t.cache_write_5m as f64)));
    }
    if t.cache_write_unsplit != 0 {
        parts.push(format!("{} unknown", tokens(t.cache_write_unsplit as f64)));
    }
    if codex_writes(t) > 0 {
        parts.push(format!(
            "{} not Claude's, n/a",
            tokens(codex_writes(t) as f64)
        ));
    }
    parts.join(", ")
}

fn cache_title(t: &Totals) -> String {
    let split = write_split(t);
    format!(
        "{} cache reads · {} cache writes{} · {} uncached input",
        tokens(t.cache_read as f64),
        tokens(t.cache_write as f64),
        if split.is_empty() {
            String::new()
        } else {
            format!(" ({split})")
        },
        tokens(t.input as f64)
    )
}

fn cache(data: &TokenData, window: &Window, tip: &Entity<Tip>) -> Option<AnyElement> {
    let t = total(&data.rows);
    if fed_tokens(&t) == 0 {
        return None;
    }
    let split = write_split(&t);
    let poor = by_task(data, &data.rows, Metric::Tokens)
        .iter()
        .filter(|u| poor_hit(&u.totals))
        .count();
    let section = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(heading("Prompt cache"))
        .child(tiles(
            window,
            vec![
                tile(
                    "Cache hit rate",
                    rate(&t),
                    format!(
                        "of {} input tokens read from the cache",
                        tokens(fed_tokens(&t) as f64)
                    ),
                    false,
                ),
                tile(
                    "Cache reads",
                    tokens(t.cache_read as f64),
                    format!("{} uncached input", tokens(t.input as f64)),
                    false,
                ),
                tile(
                    "Cache writes",
                    tokens(t.cache_write as f64),
                    if split.is_empty() {
                        "none".to_string()
                    } else {
                        split
                    },
                    false,
                ),
                tile(
                    "Low hit rate",
                    poor.to_string(),
                    format!(
                        "{} under {}%, flagged in the tables",
                        if poor == 1 { "task" } else { "tasks" },
                        js_round(POOR_HIT * 100.)
                    ),
                    false,
                ),
            ],
        ))
        .children(cache_by_day(data, tip))
        .a11y(Node::new(Role::Region));
    Some(section.into_any_element())
}

/// Each day's cache hit rate.
fn cache_by_day(data: &TokenData, tip: &Entity<Tip>) -> Option<AnyElement> {
    let days = days_of(data);
    if days.len() < 2 {
        return None;
    }
    const H: f32 = 112.;
    let per_day: Vec<(i64, Totals)> = by_day(data, &data.rows, &days)
        .into_iter()
        .map(|(day, parts)| {
            let mut t = zero();
            for p in &parts {
                add_totals(&mut t, p);
            }
            (day, t)
        })
        .collect();
    let lines = [0, 50, 100]
        .into_iter()
        .map(|v| (v as f32 / 100., format!("{v}%")))
        .collect();
    let columns = per_day.into_iter().map(|(day, t)| {
        let h = hit_rate(&t);
        let poor = poor_hit(&t);
        let rate_text = rate(&t);
        let title = cache_title(&t);
        let col = div()
            .id(ElementId::Name(format!("cache-day-{day}").into()))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(2.))
            .hover(|s| s.bg(chart::bar_hover()))
            .when_some(h, |d, h| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(((h as f32) * H).max(2.)))
                        .rounded_t(px(4.))
                        .bg(if poor {
                            Hsla::from(tw::amber_400())
                        } else {
                            hex(PALETTE[0]).into()
                        }),
                )
            });
        bind(col, tip, move || {
            div()
                .child(div().mb(px(4.)).child(chart::weekday_day_month(day)))
                .map(|d| match h {
                    None => d.child(
                        div()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("Nothing")),
                    ),
                    Some(_) => d
                        .child(
                            div().child(huntaway_a11y::text(format!("{rate_text} cache hit rate"))),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .text_color(theme::muted())
                                .child(huntaway_a11y::text(title.clone())),
                        ),
                })
                .into_any_element()
        })
    });
    Some(
        frame()
            .child(
                text(12.5, 18.75)
                    .mb(px(12.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("Hit rate by day")),
            )
            .child(
                div()
                    .relative()
                    .h(px(H))
                    .pl(px(AXIS))
                    .children(grid_lines(lines, AXIS, 40.))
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
            .child(chart::day_labels(&days, AXIS, None))
            .into_any_element(),
    )
}

// ---- tables ------------------------------------------------------------------------------------------------------

/// A table cell in the mirror (`<td>`): its text is what's in it, unless the node says.
fn td() -> Node {
    Node::new(Role::TableCell)
}

/// A fixed table's cell (`table-fixed`): `w` wide (none: the rest), `px-3`, right-aligned or not.
fn cell(w: Option<f32>, right: bool) -> Div {
    cell_as(w, right, td())
}

/// [`cell`], with its node: its text as React's `innerText` reads it, its title.
fn cell_as(w: Option<f32>, right: bool, node: Node) -> Div {
    let d = div()
        .child(huntaway_a11y::open(node))
        .px(px(12.))
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap();
    let d = match w {
        Some(w) => d.w(px(w)).flex_none(),
        None => d.flex_1().min_w_0(),
    };
    if right { d.justify_end() } else { d }
}

/// A table's frame (`overflow-x-auto rounded-lg border border-line`), the table at least `min_w` wide inside it (and
/// cut off where it's wider, as the scroller shows it before it's scrolled).
fn table(min_w: f32, head: Div, rows: Vec<AnyElement>, after: Option<AnyElement>) -> Div {
    div()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .text_size(px(12.5))
        .line_height(px(18.75))
        .child(
            div()
                .w_full()
                .min_w(px(min_w))
                .flex_none()
                .child(head)
                .children(rows),
        )
        .children(after)
}

/// A table's rows as Chromium places them ([`Rows`]), and whether a body row has come yet: `divide-y` puts a line
/// between body rows, not between the head and the first.
struct Grid {
    rows: Rows,
    body: bool,
}

impl Grid {
    fn new() -> Self {
        Grid {
            rows: Rows::new(),
            body: false,
        }
    }
    fn next(&mut self, h: f32) -> f32 {
        self.rows.next(h)
    }
    /// The next body row's height (`py-1.5` of 12.5px text), and whether it has a line over it.
    fn body_row(&mut self, h: f32) -> (f32, bool) {
        let line = std::mem::replace(&mut self.body, true);
        (self.rows.next(if line { h } else { h - 1. }), line)
    }
}

/// A head row (`bg-panel text-left text-[11.5px] text-faint`, `py-2`).
fn head_row(rows: &mut Grid) -> Div {
    div()
        .child(huntaway_a11y::open(Node::new(Role::TableHead)))
        .flex()
        .h(px(rows.next(33.25)))
        .bg(theme::panel())
        .text_size(px(11.5))
        .line_height(px(17.25))
        .text_color(theme::faint())
}

/// A body row (`py-1.5`, divided by lines).
fn body_row(rows: &mut Grid) -> Div {
    let (h, line) = rows.body_row(31.75);
    div()
        .child(huntaway_a11y::open(Node::new(Role::TableRow)))
        .flex()
        .h(px(h))
        .when(line, |d| d.border_t_1().border_color(theme::line()))
        .bg(alpha(theme::panel(), 0.6))
}

/// `Head`: the columns every breakdown has.
fn breakdown_head(first: &str, rows: &mut Grid) -> Div {
    head_row(rows)
        .child(cell(None, false).child(huntaway_a11y::text(first.to_string())))
        .child(cell(Some(64.), true).child(huntaway_a11y::text("Tokens")))
        .child(cell(Some(64.), true).child(huntaway_a11y::text("Output")))
        .child(cell(Some(80.), true).child(huntaway_a11y::text("Cost")))
        .child(cell(Some(80.), true).child(huntaway_a11y::text("Cache hit")))
        .child(cell(Some(64.), true).child(huntaway_a11y::text("Share")))
}

/// The cache hit rate, flagged when it's poor.
fn hit_cell(t: &Totals, w: f32) -> Div {
    let poor = poor_hit(t);
    let title = format!(
        "{}{}",
        if poor {
            format!("Low cache hit rate. {}.\n", poor_hint())
        } else {
            String::new()
        },
        cache_title(t)
    );
    cell_as(Some(w), true, td().text(rate(t)).title(title))
        .text_color(if poor {
            Hsla::from(tw::amber_300())
        } else {
            theme::muted().into()
        })
        .when(poor, |d| {
            d.child(
                div()
                    .mr(px(4.))
                    .child(icon(Icon::TriangleAlert, 11., tw::amber_300()))
                    .a11y(Node::new(Role::Svg).attr(
                        "class",
                        "lucide lucide-triangle-alert mr-1 inline align-[-1px]",
                    )),
            )
        })
        .child(rate(t))
}

/// `Cells`: all tokens, output, cost, the cache hit rate, and the share of the whole.
fn cells(row: Div, t: &Totals, metric: Metric, whole: f64) -> Div {
    let all = tokens(all_tokens(t) as f64);
    let all_title = format!(
        "{} input · {} cache reads · {} cache writes · {} output",
        tokens(t.input as f64),
        tokens(t.cache_read as f64),
        tokens(t.cache_write as f64),
        tokens(t.output as f64)
    );
    let cost = format!(
        "{}{}",
        if t.cost != 0. {
            usd(t.cost)
        } else {
            String::new()
        },
        if t.estimated { "*" } else { "" }
    );
    let share = pct(value(t, metric), whole);
    row.child(cell_as(Some(64.), true, td().text(all.clone()).title(all_title)).child(all))
        .child(
            cell_as(Some(64.), true, td().text(tokens(t.output as f64)))
                .text_color(theme::muted())
                .child(tokens(t.output as f64)),
        )
        .child(
            cell_as(Some(80.), true, td().text(cost))
                .text_color(theme::muted())
                .child(if t.cost != 0. {
                    usd(t.cost)
                } else {
                    String::new()
                })
                .when(t.estimated, |d| d.child(huntaway_a11y::text("*"))),
        )
        .child(hit_cell(t, 80.))
        .child(
            cell_as(Some(64.), true, td().text(share.clone()))
                .text_color(theme::faint())
                .child(share),
        )
}

fn nothing_row() -> AnyElement {
    div()
        .bg(alpha(theme::panel(), 0.6))
        .px(px(12.))
        .py(px(12.))
        .text_center()
        .text_color(theme::faint())
        .child(huntaway_a11y::text("Nothing counted"))
        .into_any_element()
}

fn by_purpose(data: &TokenData, metric: Metric) -> AnyElement {
    let groups = group_by(&data.rows, |r| purpose_of(data, r), metric);
    let whole: f64 = groups.iter().map(|g| value(&g.1, metric)).sum();
    let mut rows = Grid::new();
    let head = breakdown_head("Spent on", &mut rows);
    let mut body: Vec<AnyElement> = groups
        .iter()
        .map(|(p, t)| {
            let first = cell_as(
                None,
                false,
                td().text(format!("{}\n· {}", p.label(), uses(t)))
                    .title(p.hint()),
            )
            .gap(px(8.))
            .child(swatch(color(*p)))
            .child(div().flex_none().child(p.label()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!("· {}", uses(t)))),
            );
            cells(body_row(&mut rows).child(first), t, metric, whole).into_any_element()
        })
        .collect();
    if groups.is_empty() {
        body.push(nothing_row());
    }
    div()
        .child(heading("What they were spent on").mb(px(8.)))
        .child(table(544., head, body, None))
        .into_any_element()
}

fn by_model(rows_in: &[URow], metric: Metric) -> AnyElement {
    let groups = group_by(
        rows_in,
        |r| format!("{}\u{0}{}", r.runtime, r.model),
        metric,
    );
    let whole: f64 = groups.iter().map(|g| value(&g.1, metric)).sum();
    let mut rows = Grid::new();
    let head = breakdown_head("Model", &mut rows);
    let mut body: Vec<AnyElement> = groups
        .iter()
        .map(|(k, t)| {
            let (runtime, model) = k.split_once('\u{0}').unwrap_or(("", k));
            let first = cell_as(
                None,
                false,
                td().text(format!("{model} · {}", runtime_name(runtime)))
                    .title(format!("{model}, in {}", uses(t))),
            )
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .child(huntaway_a11y::text(format!("{model}\u{a0}"))),
            )
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .truncate()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(format!("· {}", runtime_name(runtime)))),
            );
            cells(body_row(&mut rows).child(first), t, metric, whole).into_any_element()
        })
        .collect();
    if groups.is_empty() {
        body.push(nothing_row());
    }
    div()
        .child(heading("Models").mb(px(8.)))
        .child(table(544., head, body, None))
        .into_any_element()
}

fn task_label(data: &TokenData, task_id: &str) -> Div {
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
                .w(px(64.))
                .flex_none()
                .truncate()
                .font_family(theme::MONO)
                .text_size(px(11.5))
                .text_color(theme::faint())
                .child(t.map_or(String::new(), |t| t.key.clone())),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(t.map_or_else(|| "Deleted task".to_string(), |t| t.title.clone())),
        )
}

const SPLIT: [Purpose; 4] = [
    Purpose::Task,
    Purpose::Review,
    Purpose::Summary,
    Purpose::Compaction,
];

fn sum_parts(u: &TaskUsage, ps: &[Purpose]) -> Option<Totals> {
    let parts: Vec<&Totals> = ps.iter().filter_map(|p| u.parts.get(p)).collect();
    if parts.is_empty() {
        return None;
    }
    let mut t = zero();
    for p in parts {
        add_totals(&mut t, p);
    }
    Some(t)
}

fn tasks(
    view: &TokenStats,
    data: &TokenData,
    metric: Metric,
    cx: &mut Context<TokenStats>,
) -> Option<AnyElement> {
    let list = by_task(data, &data.rows, metric);
    if list.is_empty() {
        return None;
    }
    let n = list.len();
    let shown: Vec<&TaskUsage> = if view.all_tasks {
        list.iter().collect()
    } else {
        list.iter().take(20).collect()
    };
    let part = |u: &TaskUsage, p: Purpose| {
        let t = if p == Purpose::Task {
            sum_parts(u, &[Purpose::Task, Purpose::Scratch, Purpose::Group])
        } else {
            u.parts.get(&p).cloned()
        };
        t.filter(|t| value(t, metric) != 0.)
            .map_or(String::new(), |t| format(value(&t, metric), metric))
    };
    let mut rows = Grid::new();
    let head = head_row(&mut rows)
        .child(cell(None, false).child(huntaway_a11y::text("Task")))
        .children(SPLIT.iter().map(|p| {
            cell(Some(96.), true).child(if *p == Purpose::Task {
                "Its agent"
            } else {
                p.label()
            })
        }))
        .child(cell(Some(96.), true).child(huntaway_a11y::text("Total")))
        .child(cell(Some(80.), true).child(huntaway_a11y::text("Cache hit")))
        .child(cell(Some(144.), false).child(huntaway_a11y::text("Model")));
    let this = cx.entity().downgrade();
    let body: Vec<AnyElement> = shown
        .iter()
        .map(|u| {
            let id = u.task_id.clone();
            let open = this.clone();
            let models = match u.models.len() {
                0 => div(),
                1 => div().child(u.models[0].0.clone()),
                k => div().child(u.models[0].0.clone()).child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!("\u{a0}+{}", k - 1))),
                ),
            };
            body_row(&mut rows)
                .id(ElementId::Name(format!("token-task-{}", u.task_id).into()))
                .cursor_pointer()
                .hover(|s| s.bg(theme::raised()))
                .on_click(move |_, _, cx| {
                    let Some(t) = open.upgrade() else { return };
                    let v = t.read(cx);
                    let known = v
                        .data
                        .as_ref()
                        .is_some_and(|d| d.named.tasks.contains_key(&id));
                    let app = v.app.clone();
                    if known {
                        let route = Route::Task {
                            task_id: id.clone(),
                        };
                        app.update(cx, |a, cx| a.go(&route, cx));
                    }
                })
                .child(
                    div()
                        .child(huntaway_a11y::open(td().text({
                            let t = data.named.tasks.get(&u.task_id);
                            format!(
                                "{}\n{}",
                                t.map_or(String::new(), |t| t.key.clone()),
                                t.map_or_else(|| "Deleted task".to_string(), |t| t.title.clone())
                            )
                        })))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(8.))
                        .pr(px(12.))
                        // Where a subproject's toggle was: the labels stay where they were.
                        .child(div().w(px(21.)).flex_none())
                        .child(task_label(data, &u.task_id)),
                )
                .children(SPLIT.iter().map(|p| {
                    cell_as(Some(96.), true, td().text(part(u, *p)))
                        .text_color(theme::muted())
                        .child(part(u, *p))
                }))
                .child(
                    cell_as(
                        Some(96.),
                        true,
                        td().text(format(value(&u.totals, metric), metric)),
                    )
                    .child(format(value(&u.totals, metric), metric)),
                )
                .child(hit_cell(&u.totals, 80.))
                .child(
                    cell_as(
                        Some(144.),
                        false,
                        td().text(format!(
                            "{}{}",
                            u.models.first().map_or("", |m| m.0.as_str()),
                            if u.models.len() > 1 {
                                format!(" +{}", u.models.len() - 1)
                            } else {
                                String::new()
                            }
                        )),
                    )
                    .text_color(theme::muted())
                    .child(models.min_w_0().truncate().flex()),
                )
                .into_any_element()
        })
        .collect();
    let more = (!view.all_tasks && n > shown.len()).then(|| {
        let t = cx.entity().downgrade();
        div()
            .id("token-tasks-all")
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
                let _ = t.update(cx, |v, cx| {
                    v.all_tasks = true;
                    cx.notify();
                });
            })
            .child(huntaway_a11y::text(format!("Show all {n}")))
            .into_any_element()
    });
    Some(
        div()
            .child(
                text(13., 19.5)
                    .mb(px(8.))
                    .flex()
                    .child(huntaway_a11y::text("Tasks\u{a0}"))
                    .child(
                        div()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(format!(
                                "· {}, with their reviews, summaries and compactions",
                                metric.label().to_lowercase()
                            ))),
                    ),
            )
            .child(table(976., head, body, more))
            .into_any_element(),
    )
}

// ---- reviews -----------------------------------------------------------------------------------------------------

fn reviews(data: &TokenData, window: &Window) -> AnyElement {
    let tasks = reviews_by_task(data);
    let all: Vec<&UReview> = data.reviews.iter().collect();
    let s = summarise(&all, &tasks);
    let section = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(heading("Reviews"));
    if s.reviews == 0 {
        return section
            .child(empty("No reviews in this range", 24.))
            .into_any_element();
    }
    let rounds: HashSet<(String, i64)> = data
        .reviews
        .iter()
        .map(|r| (r.task_id.clone(), r.round))
        .collect();
    let implementers = by_implementer(data, &tasks);
    let reviewers = by_reviewer(&data.reviews);
    section
        .child(tiles(
            window,
            vec![
                tile(
                    "Reviews",
                    s.reviews.to_string(),
                    format!(
                        "of {}, in {}",
                        plural_s(s.tasks, "task"),
                        plural_s(rounds.len(), "round")
                    ),
                    false,
                ),
                tile(
                    "Found serious issues",
                    pct(s.with_issues as f64, s.reviews as f64),
                    format!(
                        "{} in {}",
                        plural_s(s.serious as usize, "issue"),
                        plural_s(s.with_issues, "review")
                    ),
                    false,
                ),
                tile(
                    "Passed the first round",
                    pct(s.first_passed as f64, s.tasks as f64),
                    format!("{} of {}", s.first_passed, plural_s(s.tasks, "task")),
                    false,
                ),
                tile(
                    "Noted minor issues",
                    pct(s.minor_noted as f64, s.reviews as f64),
                    format!(
                        "{} of {} got {}",
                        s.minor_tasks_followed_up,
                        plural_s(s.minor_tasks, "task"),
                        plural_s(s.follow_ups, "follow-up")
                    ),
                    false,
                ),
            ],
        ))
        .child(serious_issues(data, window))
        .child(two_columns(
            window,
            review_table(
                "By the model that did the work",
                "Model",
                &implementers,
                true,
            ),
            review_table("By reviewer", "Reviewer", &reviewers, false),
        ))
        .into_any_element()
}

/// An auto-layout table's column (`table w-full` without `table-fixed`): as wide as its widest text, and the spare
/// width shared out in proportion to those widths, as Chromium shares it (context.rs's `auto_col`).
fn auto_col(width: f32, right: bool) -> Div {
    let d = div()
        .child(huntaway_a11y::open(td()))
        .flex_grow(width)
        .flex_shrink_0()
        .flex_basis(px(width))
        .px(px(12.))
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap();
    if right { d.justify_end() } else { d }
}

fn issue_texts(c: Option<&IssueCell>) -> (String, String) {
    match c {
        None => ("–".into(), String::new()),
        Some(c) => (
            format!("{} ", c.serious),
            format!("· {:.1}/task", c.serious as f64 / c.tasks as f64),
        ),
    }
}

/// Serious issues found in each model's work, at each effort it worked at and across all of them.
fn serious_issues(data: &TokenData, window: &Window) -> AnyElement {
    let issues = issues_by_model_and_effort(data, &data.reviews);
    let mut all_rows: Vec<&super::tokens_data::IssueRow> = issues.models.iter().collect();
    all_rows.push(&issues.total);
    let measure = |s: &str, size: f32| {
        f32::from(huntaway_widgets::text::text_width(
            window,
            s,
            theme::SANS,
            size,
            gpui::FontWeight::NORMAL,
        ))
    };
    // Each column's texts: the model, all efforts, then each effort.
    let mut heads: Vec<String> = vec!["Model".into(), "All efforts".into()];
    heads.extend(issues.efforts.iter().map(|e| effort_label(e).to_string()));
    let cell_of = |row: &super::tokens_data::IssueRow, k: usize| -> (String, String) {
        match k {
            0 => (row.model.clone(), String::new()),
            1 => issue_texts(Some(&row.all)),
            k => issue_texts(row.by_effort.get(&issues.efforts[k - 2])),
        }
    };
    let widths: Vec<f32> = (0..heads.len())
        .map(|k| {
            all_rows
                .iter()
                .map(|r| {
                    let (a, b) = cell_of(r, k);
                    measure(&format!("{a}{b}"), 12.5)
                })
                .fold(measure(&heads[k], 11.5), f32::max)
                + 24.
        })
        .collect();
    let mut rows = Grid::new();
    let head = head_row(&mut rows).children(
        heads
            .iter()
            .enumerate()
            .map(|(k, h)| auto_col(widths[k], k > 0).child(huntaway_a11y::text(h.clone()))),
    );
    let body: Vec<AnyElement> = all_rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let overall = i == all_rows.len() - 1;
            let r = body_row(&mut rows).when(overall, |d| d.bg(alpha(theme::raised(), 0.4)));
            r.children((0..heads.len()).map(|k| {
                let (a, b) = cell_of(row, k);
                let c = auto_col(widths[k], k > 0);
                if k > 0 && b.is_empty() {
                    c.child(
                        div()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(a)),
                    )
                } else {
                    c.child(div().flex_none().child(huntaway_a11y::text(a)))
                        .when(!b.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(b)),
                            )
                        })
                }
            }))
            .into_any_element()
        })
        .collect();
    div()
        .child(
            text(12.5, 18.75)
                .mb(px(8.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text("Serious issues by model and effort")),
        )
        .child(table(544., head, body, None))
        .a11y(Node::new(Role::Generic))
        .into_any_element()
}

fn review_table(
    title: &'static str,
    first: &'static str,
    rows_in: &[(String, ReviewSummary)],
    implementer: bool,
) -> AnyElement {
    let mut rows = Grid::new();
    let (a, b, c) = if implementer {
        ("Tasks", "First pass", "Rounds of fixes")
    } else {
        ("Reviews", "Found issues", "Minor listed")
    };
    let head = head_row(&mut rows)
        .child(cell(None, false).child(huntaway_a11y::text(first)))
        .child(cell(Some(64.), true).child(huntaway_a11y::text(a)))
        .child(cell(Some(96.), true).child(huntaway_a11y::text(b)))
        .child(cell(Some(112.), true).child(huntaway_a11y::text(c)))
        .child(cell(Some(80.), true).child(huntaway_a11y::text("Serious")));
    let faint = |s: String| {
        div()
            .text_color(theme::faint())
            .child(huntaway_a11y::text(s))
    };
    let body: Vec<AnyElement> = rows_in
        .iter()
        .map(|(key, s)| {
            let row = body_row(&mut rows).child(
                cell(None, false).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(huntaway_a11y::text(key.clone())),
                ),
            );
            let row = if implementer {
                row.child(cell(Some(64.), true).child(huntaway_a11y::text(s.tasks.to_string())))
                    .child(
                        cell(Some(96.), true)
                            .child(huntaway_a11y::text(format!(
                                "{} ",
                                pct(s.first_passed as f64, s.tasks as f64)
                            )))
                            .child(faint(format!("· {}", s.first_passed))),
                    )
                    .child(
                        cell_as(
                            Some(112.),
                            true,
                            td().text(if s.tasks > 0 {
                                format!("{:.1}", s.rounds_with_issues as f64 / s.tasks as f64)
                            } else {
                                "–".into()
                            }),
                        )
                        .text_color(theme::muted())
                        .child(if s.tasks > 0 {
                            format!("{:.1}", s.rounds_with_issues as f64 / s.tasks as f64)
                        } else {
                            "–".into()
                        }),
                    )
            } else {
                row.child(cell(Some(64.), true).child(huntaway_a11y::text(s.reviews.to_string())))
                    .child(
                        cell(Some(96.), true)
                            .child(huntaway_a11y::text(format!(
                                "{} ",
                                pct(s.with_issues as f64, s.reviews as f64)
                            )))
                            .child(faint(format!("· {}", s.with_issues))),
                    )
                    .child(
                        cell_as(
                            Some(112.),
                            true,
                            td().text(if s.minor_listed > 0 {
                                format!("{} in {}", s.minor, s.minor_listed)
                            } else {
                                "–".into()
                            }),
                        )
                        .text_color(theme::muted())
                        .child(if s.minor_listed > 0 {
                            format!("{} in {}", s.minor, s.minor_listed)
                        } else {
                            "–".into()
                        }),
                    )
            };
            row.child(
                cell(Some(80.), true)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(s.serious.to_string())),
            )
            .into_any_element()
        })
        .collect();
    div()
        .child(
            text(12.5, 18.75)
                .mb(px(8.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(title)),
        )
        .child(table(544., head, body, None))
        .a11y(Node::new(Role::Generic))
        .into_any_element()
}

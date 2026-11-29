//! The kanban board's columns (taskBoard/Columns.tsx, Cards.tsx, DropColumn.tsx): a column for each status but Ready
//! for merge, which is a label in the header; Backlog closed and the empty To do and Needs attention drawn as strips;
//! where a dragged card would go; and the narrow layout's one column at a time, picked by its tab.
//!
//! HOOK(G2.3): stacks gathered into one card take their levels' places in [`cards`], and the pens' rows (Lanes.tsx)
//! replace [`kanban`] in a pen view.

use gpui::{
    AnyElement, Context, DragMoveEvent, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::*, px,
};
use huntaway_protocol::domain::Status;
use huntaway_widgets::status::status_icon;
use huntaway_widgets::theme::{self, alpha};

use super::card::{self, CardEnv, DraggedTask};
use super::{TaskBoard, status_color};
use crate::model::{self, BoardTasks, SortKey, StripAction, ws};
use crate::parts::{icon, text, vertical_text};

/// What a column with nothing to show says (`emptyText`).
fn empty_text(tasks: &BoardTasks, s: Status, narrow: bool) -> &'static str {
    if !tasks.column(s).is_empty() {
        "No matching tasks"
    } else if narrow {
        "No tasks"
    } else if s == Status::InProgress {
        "Drop a task here to start its agent"
    } else if s == Status::ReadyForMerge {
        "Drop a task here to have its agent merge it"
    } else {
        "No tasks"
    }
}

/// The line where a dragged card would go (`DropLine`).
fn drop_line(s: Status) -> AnyElement {
    div()
        .mb(px(8.))
        .h(px(2.))
        .rounded_full()
        .bg(status_color(s))
        .into_any_element()
}

/// A column's cards, with where a dragged one would go, and what it says with none (`Cards`).
pub fn cards(
    b: &TaskBoard,
    tasks: &BoardTasks,
    env: &CardEnv,
    s: Status,
    cx: &Context<TaskBoard>,
) -> Vec<AnyElement> {
    let list = tasks.shown(s);
    let here = b.drop_target.as_ref().filter(|t| t.status == s);
    let mut out: Vec<AnyElement> = list
        .iter()
        .map(|t| {
            let line = here
                .is_some_and(|h| h.before.as_deref() == Some(t.id.as_str()))
                .then(|| drop_line(s));
            div()
                .flex()
                .flex_col()
                .children(line)
                .children(card::pen_label(t, env))
                .child(card::task_card(t, env, false))
                .into_any_element()
        })
        .collect();
    if b.sort(cx) == SortKey::Manual && here.is_some_and(|h| h.before.is_none()) {
        out.push(drop_line(s));
    }
    if list.is_empty() {
        out.push(
            div()
                .px(px(8.))
                .py(px(24.))
                .text_center()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(theme::faint())
                .child(empty_text(tasks, s, env.narrow))
                .into_any_element(),
        );
    }
    if s == Status::Done && !tasks.shown_archived.is_empty() {
        out.push(
            div()
                .id("archived")
                .flex()
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(px(6.))
                .py(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(theme::faint())
                .hover(|s| s.bg(alpha(theme::raised(), 0.4)).text_color(theme::fg()))
                .child(icon("archive", 12., theme::faint()))
                .child(format!("{} archived", tasks.shown_archived.len()))
                .on_click(cx.listener(|b, _, _, cx| b.show_archived(cx)))
                .into_any_element(),
        );
    }
    out
}

/// A column or strip that takes dropped cards (`DropColumn`): it says where a dragged card would go as it moves.
fn drop_column(
    id: SharedString,
    s: Status,
    ids: Vec<String>,
    hot: bool,
    cx: &Context<TaskBoard>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .h_full()
        .rounded(px(12.))
        .border_1()
        .map(|d| {
            if hot {
                d.border_color(alpha(theme::accent(), 0.4))
                    .bg(alpha(theme::accent(), 0.03))
            } else {
                d.border_color(alpha(theme::line(), 0.7))
                    .bg(alpha(theme::panel(), 0.5))
            }
        })
        .on_drag_move(
            cx.listener(move |b, e: &DragMoveEvent<DraggedTask>, _, cx| {
                if e.bounds.contains(&e.event.position) {
                    b.drag_over(s, &ids, e.event.position.y, cx);
                } else if b.drop_target.as_ref().is_some_and(|t| t.status == s) {
                    b.drag_left(cx);
                }
            }),
        )
        .on_drop(cx.listener(move |b, d: &DraggedTask, _, cx| b.dropped(d, s, cx)))
}

/// A small square icon button (`IconButton` with `h-6 w-6`).
fn small_button(id: SharedString, name: &str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(theme::white(0.05)))
        .child(icon(name, 14., theme::muted()))
}

/// The kanban board: a column for each status shown but Ready for merge (`Kanban`).
pub fn kanban(
    b: &TaskBoard,
    tasks: &BoardTasks,
    env: &CardEnv,
    width: f32,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let backlog_open = b.backlog_open(cx);
    let statuses: Vec<Status> = tasks
        .shown_statuses
        .iter()
        .copied()
        .filter(|s| *s != Status::ReadyForMerge)
        .collect();
    let strips: Vec<bool> = statuses
        .iter()
        .map(|s| model::as_strip(*s, tasks.shown(*s).len(), backlog_open))
        .collect();
    // How wide each full column is, to know whether its cards have room for their badges' words (`Wide`, a container
    // query on the card): the board's width less its padding, the strips and the gaps, shared, at least 240.
    let full = strips.iter().filter(|s| !**s).count().max(1) as f32;
    let column_w = ((width
        - 32.
        - 40. * strips.iter().filter(|s| **s).count() as f32
        - 12. * (statuses.len().saturating_sub(1)) as f32)
        / full)
        .max(240.);
    let mut env = env.clone();
    // The column's border, its list's padding, the card's border and padding.
    env.wide = column_w - 2. - 16. - 2. - 24. >= 254.;
    let can_add_tasks =
        !tasks.projects.is_empty() || matches!(b.kind, model::BoardKind::Profile { .. });
    let columns: Vec<AnyElement> = statuses
        .iter()
        .zip(&strips)
        .map(|(&s, &strip)| {
            let count = tasks.shown(s).len();
            let ids: Vec<String> = tasks.shown(s).iter().map(|t| t.id.clone()).collect();
            let hot = b.drop_target.as_ref().is_some_and(|t| t.status == s);
            let id = SharedString::from(format!("column-{}", s.as_str()));
            if strip {
                let (action, title) = model::strip_action(s, count, can_add_tasks);
                drop_column(id, s, ids, hot, cx)
                    .w(px(40.))
                    .min_w(px(40.))
                    .flex_none()
                    .child(strip_inside(s, count, action, title, cx))
                    .into_any_element()
            } else {
                drop_column(id, s, ids, hot, cx)
                    .w(px(240.))
                    .min_w(px(240.))
                    .flex_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(12.))
                            .pt(px(12.))
                            .pb(px(7.))
                            .child(status_icon(ws(s), 14))
                            .child(text(12.5, 18.75).child(model::status_label(s)))
                            .child(
                                text(12., 18.)
                                    .text_color(theme::faint())
                                    .child(count.to_string()),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .when(can_add_tasks && model::can_add(s), |d| {
                                        // HOOK(G2.4): New task's dialog in this column.
                                        d.child(small_button(
                                            format!("new-in-{}", s.as_str()).into(),
                                            "plus",
                                        ))
                                    })
                                    .when(s == Status::Backlog, |d| {
                                        d.child(
                                            small_button("collapse-backlog".into(), "chevron-left")
                                                .on_click(
                                                    cx.listener(|b, _, _, cx| b.toggle_backlog(cx)),
                                                ),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("cards-{}", s.as_str())))
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .gap(px(8.))
                            .px(px(8.))
                            .pt(px(1.))
                            .pb(px(12.))
                            .children(cards(b, tasks, &env, s, cx)),
                    )
                    .into_any_element()
            }
        })
        .collect();
    div()
        .id("kanban")
        .flex_1()
        .min_h_0()
        .overflow_x_scroll()
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|b, _, _, cx| {
                b.dragging = None;
                b.drag_left(cx);
            }),
        )
        .child(
            div()
                .flex()
                .h_full()
                .min_w_full()
                .gap(px(12.))
                .p(px(16.))
                .children(columns),
        )
}

/// A column drawn as a strip: its icon, count and name down it, and what clicking it does (`ColumnStrip`).
fn strip_inside(
    s: Status,
    count: usize,
    action: StripAction,
    title: String,
    cx: &Context<TaskBoard>,
) -> impl IntoElement {
    let clickable = action != StripAction::Nothing;
    div()
        .id(SharedString::from(format!("strip-{}", s.as_str())))
        .flex()
        .flex_col()
        .size_full()
        .items_center()
        .gap(px(8.))
        .rounded(px(12.))
        .pt(px(12.))
        .text_color(theme::muted())
        .tooltip(huntaway_widgets::tooltip::text(title))
        .when(clickable, |d| {
            d.cursor_pointer()
                .hover(|st| st.bg(alpha(theme::raised(), 0.4)))
                .child(icon(
                    if action == StripAction::NewTask {
                        "plus"
                    } else {
                        "chevron-right"
                    },
                    14.,
                    theme::faint(),
                ))
                .on_click(cx.listener(move |b, _, _, cx| {
                    if action == StripAction::OpenBacklog {
                        b.toggle_backlog(cx);
                    }
                    // HOOK(G2.4): StripAction::NewTask opens New task's dialog in this column.
                }))
        })
        .child(status_icon(ws(s), 14))
        .child(
            text(12., 18.)
                .text_color(theme::faint())
                .child(count.to_string()),
        )
        .child(vertical_text(model::status_label(s), theme::muted()))
}

/// The narrow layout's board: one column at a time, picked by its tab above it (`NarrowColumns`).
pub fn narrow_columns(
    b: &TaskBoard,
    tasks: &BoardTasks,
    env: &CardEnv,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let shown = b.narrow_column(tasks, cx);
    let at = tasks
        .shown_statuses
        .iter()
        .position(|s| *s == shown)
        .unwrap_or(0);
    b.tabs_scroll.scroll_to_item(at);
    let can_add_tasks =
        !tasks.projects.is_empty() || matches!(b.kind, model::BoardKind::Profile { .. });
    let ids: Vec<String> = tasks.shown(shown).iter().map(|t| t.id.clone()).collect();
    let mut env = env.clone();
    env.wide = true;
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id("column-tabs")
                .flex()
                .flex_none()
                .gap(px(6.))
                .overflow_x_scroll()
                .track_scroll(&b.tabs_scroll)
                .border_b_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(8.))
                .children(tasks.shown_statuses.iter().map(|&s| {
                    let on = s == shown;
                    div()
                        .id(SharedString::from(format!("tab-{}", s.as_str())))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .h(px(36.))
                        .px(px(12.))
                        .rounded_full()
                        .border_1()
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .line_height(px(18.75))
                        .map(|d| {
                            if on {
                                d.border_color(alpha(theme::accent(), 0.5))
                                    .bg(alpha(theme::accent(), 0.1))
                                    .text_color(theme::fg())
                            } else {
                                d.border_color(theme::line()).text_color(theme::muted())
                            }
                        })
                        .child(status_icon(ws(s), 13))
                        .child(model::status_label(s))
                        .child(
                            div()
                                .text_color(theme::faint())
                                .child(tasks.shown(s).len().to_string()),
                        )
                        .on_click(cx.listener(move |b, _, _, cx| b.pick_column(s, cx)))
                })),
        )
        .child(
            div()
                .id(SharedString::from(format!("panel-{}", shown.as_str())))
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .gap(px(8.))
                .px(px(12.))
                .pt(px(12.))
                .pb(px(24.))
                .on_drag_move(
                    cx.listener(move |b, e: &DragMoveEvent<DraggedTask>, _, cx| {
                        if e.bounds.contains(&e.event.position) {
                            b.drag_over(shown, &ids, e.event.position.y, cx);
                        }
                    }),
                )
                .on_drop(cx.listener(move |b, d: &DraggedTask, _, cx| b.dropped(d, shown, cx)))
                .children(cards(b, tasks, &env, shown, cx))
                .when(can_add_tasks && model::can_add(shown), |d| {
                    // HOOK(G2.4): New task's dialog in this column.
                    d.child(
                        div()
                            .id("new-in-column")
                            .flex()
                            .flex_none()
                            .h(px(40.))
                            .w_full()
                            .items_center()
                            .justify_center()
                            .gap(px(6.))
                            .rounded(px(8.))
                            .border_1()
                            .border_dashed()
                            .border_color(theme::line())
                            .text_size(px(12.5))
                            .text_color(theme::muted())
                            .child(icon("plus", 14., theme::muted()))
                            .child(format!("New task in {}", model::status_label(shown))),
                    )
                }),
        )
}

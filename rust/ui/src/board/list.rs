//! The list view (taskBoard/ListView.tsx): a section for each status, which folds, then the archived tasks; a task
//! dragged onto a section moves there.

use gpui::{
    AnyElement, Context, DragMoveEvent, IntoElement, ParentElement, SharedString, Styled, Window,
    div, prelude::*, px,
};
use huntaway_protocol::domain::Status;
use huntaway_widgets::status::status_icon;
use huntaway_widgets::theme::{self, alpha};

use super::card::{self, CardEnv, DraggedTask};
use super::{TaskBoard, status_color};
use crate::model::{self, BoardTasks, HTask, SortKey, ws};
use crate::parts::{icon, text};
use huntaway_a11y::{A11yExt as _, Node, Role};

fn rows(
    items: &[HTask],
    env: &CardEnv,
    s: Option<Status>,
    b: &TaskBoard,
    hot: bool,
    manual: bool,
    window: &Window,
) -> impl IntoElement {
    let target = b
        .drop_target
        .as_ref()
        .filter(|t| Some(t.status) == s)
        .cloned();
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(if hot {
            alpha(theme::accent(), 0.4)
        } else {
            theme::line().into()
        })
        .children(items.iter().enumerate().map(|(i, t)| {
            let line = target
                .as_ref()
                .filter(|x| x.before.as_deref() == Some(t.id.as_str()))
                .map(|x| div().h(px(2.)).bg(status_color(x.status)));
            // On a phone a row is two lines (its marks, then its title): 71.5px, 72.5 with the border.
            let pitch = if env.narrow { 72.5 } else { 40.5 };
            // Chromium's row of one line is 39.5px (40.5 with the border above it): whole pixels here, alternating so
            // each starts where Chromium's does.
            let top = |i: usize| {
                if i == 0 {
                    0.
                } else {
                    (i as f32 * pitch - 1. + 0.5).floor()
                }
            };
            div()
                .flex()
                .flex_col()
                .min_h(px(top(i + 1) - top(i)))
                .when(i > 0, |d| d.border_t_1().border_color(theme::line()))
                .children(line)
                .child(card::task_row(t, env, window))
        }))
        .when(
            manual && target.as_ref().is_some_and(|x| x.before.is_none()),
            |d| d.child(div().h(px(2.)).bg(status_color(s.unwrap_or(Status::Todo)))),
        )
}

/// A section's heading: its chevron, icon, name and count, which folds it.
fn heading(
    id: SharedString,
    icon_el: AnyElement,
    label: &'static str,
    count: usize,
    open: bool,
    ring: bool,
    title: Option<&'static str>,
) -> gpui::Stateful<gpui::Div> {
    let mut node = Node::new(Role::Button);
    if let Some(t) = title {
        node = node.title(t);
    }
    div()
        .id(id)
        .child(huntaway_a11y::open(node))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .cursor_pointer()
        .when(ring, |d| {
            d.border_1().border_color(alpha(theme::accent(), 0.4))
        })
        .child(icon(
            if open {
                "chevron-down"
            } else {
                "chevron-right"
            },
            14.,
            theme::faint(),
        ))
        .child(icon_el)
        .child(
            text(13., 19.5)
                .child(label)
                .a11y(Node::new(Role::Heading(2)).text(label)),
        )
        .child(
            text(12., 18.)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(count.to_string())),
        )
}

fn dashed(t: &'static str, hot: bool) -> impl IntoElement {
    div()
        .rounded(px(8.))
        .border_1()
        .border_dashed()
        .border_color(if hot {
            alpha(theme::accent(), 0.4)
        } else {
            theme::line().into()
        })
        .when(hot, |d| d.bg(alpha(theme::accent(), 0.03)))
        .px(px(16.))
        .py(px(16.))
        .text_center()
        .text_size(px(12.5))
        .line_height(px(18.75))
        .text_color(theme::faint())
        .child(huntaway_a11y::text(t))
}

/// The list view (`ListView`).
pub fn list_view(
    b: &TaskBoard,
    tasks: &BoardTasks,
    env: &CardEnv,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let manual = b.sort(cx) == SortKey::Manual;
    let backlog_open = b.backlog_open(cx);
    let can_add_tasks =
        !tasks.projects.is_empty() || matches!(b.kind, model::BoardKind::Profile { .. });
    let mut env = env.clone();
    env.wide = true;
    let narrow = env.narrow;
    let sections: Vec<AnyElement> = tasks
        .shown_statuses
        .iter()
        .map(|&s| {
            let items = tasks.shown(s);
            let open = if s == Status::Backlog {
                backlog_open
            } else {
                !b.collapsed.contains(&s)
            };
            let hot = b.drop_target.as_ref().is_some_and(|t| t.status == s);
            let ids: Vec<String> = items.iter().map(|t| t.id.clone()).collect();
            let label = model::status_label(s);
            div()
                .id(SharedString::from(format!("section-{}", s.as_str())))
                .flex()
                .flex_col()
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
                .child(
                    div()
                        .when(open, |d| d.mb(px(8.)))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            heading(
                                format!("toggle-{}", s.as_str()).into(),
                                status_icon(ws(s), 14).into_any_element(),
                                label,
                                items.len(),
                                open,
                                !open && hot,
                                None,
                            )
                            .on_click(cx.listener(
                                move |b, _, _, cx| {
                                    if s == Status::Backlog {
                                        b.toggle_backlog(cx);
                                    } else {
                                        if !b.collapsed.remove(&s) {
                                            b.collapsed.insert(s);
                                        }
                                        cx.notify();
                                    }
                                },
                            )),
                        )
                        .when(can_add_tasks && model::can_add(s), |d| {
                            // HOOK(G2.4): New task's dialog in this section.
                            d.child(
                                div()
                                    .id(SharedString::from(format!("list-new-{}", s.as_str())))
                                    .child(huntaway_a11y::open(
                                        Node::new(Role::Button)
                                            .title(format!("New task in {label}")),
                                    ))
                                    .on_click(cx.listener(move |b, _, window, cx| {
                                        b.new_task_in(s, window, cx)
                                    }))
                                    .ml_auto()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(if narrow { 36. } else { 28. }))
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .hover(|st| st.bg(theme::white(0.05)))
                                    .child(icon("plus", 14., theme::muted())),
                            )
                        }),
                )
                .when(open, |d| {
                    if items.is_empty() {
                        let t = if tasks.column(s).is_empty() {
                            if s == Status::InProgress {
                                "Drop a task here to start its agent"
                            } else if s == Status::ReadyForMerge {
                                "Drop a task here to have its agent merge it"
                            } else {
                                "No tasks"
                            }
                        } else {
                            "No matching tasks"
                        };
                        d.child(dashed(t, hot))
                    } else {
                        d.child(rows(items, &env, Some(s), b, hot, manual, window))
                    }
                })
                .a11y(
                    Node::new(Role::Region)
                        .key(format!("section:{}", s.as_str()))
                        .attr("data-status", s.as_str()),
                )
                .into_any_element()
        })
        .collect();
    let archived_open = b.archived_open(cx);
    let archived = b.query.shows_status(Status::Done).then(|| {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .when(archived_open, |d| d.mb(px(8.)))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        heading(
                            "toggle-archived".into(),
                            icon("archive", 14., theme::faint()).into_any_element(),
                            "Archived",
                            tasks.shown_archived.len(),
                            archived_open,
                            false,
                            Some("Tasks done for two days or more"),
                        )
                        .on_click(
                            cx.listener(move |b, _, _, cx| b.set_archived_open(!archived_open, cx)),
                        ),
                    ),
            )
            .when(archived_open, |d| {
                if tasks.shown_archived.is_empty() {
                    d.child(dashed(
                        if tasks.archived.is_empty() {
                            "Tasks done for two days move here"
                        } else {
                            "No matching tasks"
                        },
                        false,
                    ))
                } else {
                    d.child(rows(
                        &tasks.shown_archived,
                        &env,
                        None,
                        b,
                        false,
                        false,
                        window,
                    ))
                }
            })
            .a11y(
                Node::new(Role::Region)
                    .key("archived-tasks")
                    .attr("id", "archived-tasks"),
            )
    });
    // The list's first child is its mirror node's marker.
    let to = sections.len() + 1;
    if b.to_archived.take() {
        b.list_scroll.scroll_to_top_of_item(to);
    }
    div()
        .id("list-view")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&b.list_scroll)
        .child(huntaway_a11y::open(
            Node::new(Role::Generic)
                .attr("class", "overflow-y-auto")
                .scroll_handle(&b.list_scroll),
        ))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|b, _, _, cx| {
                b.dragging = None;
                b.drag_left(cx);
            }),
        )
        .flex()
        .flex_col()
        .gap(px(20.))
        .p(px(if env.narrow { 12. } else { 24. }))
        .children(sections.into_iter().map(|s| div().flex_none().child(s)))
        .children(archived.map(|a| div().flex_none().child(a)))
        .child(huntaway_a11y::close_scroller())
}

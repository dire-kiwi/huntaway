//! The profile board's Active and Inactive views (taskBoard/Lanes.tsx, HA-292): the tasks in the active (or inactive)
//! pens, in a row for each pen, in the pens' order. A row's header says its pen's name and count, collapses it (kept
//! in `ia.pen.collapsed.<profile>`) and makes a task in its pen; on the kanban board the row has a cell in each
//! column, which a dropped task goes in (its column and the row's pen); the list view has a section of its tasks for
//! each row.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, DragMoveEvent, Entity, IntoElement, ParentElement, SharedString,
    Styled, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_protocol::domain::Status;
use huntaway_widgets::status::status_icon;
use huntaway_widgets::text::TextStyles as _;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};

use crate::board::TaskBoard;
use crate::board::card::{self, CardEnv, DraggedTask};
use crate::board::column::small_button;
use crate::extras::Extras;
use crate::model::{self, BoardTasks, HTask, ws};
use crate::pens::{self, PenTab};

/// The rows of a pen view: its tabs (the active or the inactive pens) and those collapsed to their headers.
pub struct Lanes {
    pub tabs: Vec<PenTab>,
    pub collapsed: HashSet<String>,
    pub empty: &'static str,
}

/// The rows the board shows: in the Active or Inactive view of a profile's board; None otherwise.
pub fn lanes(e: &Entity<Extras>, cx: &App) -> Option<Lanes> {
    let x = e.read(cx);
    if !x.in_lanes() {
        return None;
    }
    let tabs = x.tabs();
    Some(Lanes {
        tabs: pens::view_tabs(&tabs, &x.pen_tab)
            .into_iter()
            .cloned()
            .collect(),
        collapsed: x.collapsed_lanes(cx),
        empty: if x.pen_tab == pens::ACTIVE_VIEW {
            "No pen is active: pick one from the inactive pens to mark it active"
        } else {
            "No pen is inactive: a pen's tab's menu marks it inactive"
        },
    })
}

fn in_lane(lane: &PenTab, t: &HTask) -> bool {
    pens::in_tab(lane, &t.host_id, t)
}

/// A task dropped on a row (its header, or a cell): into the row's pen, if it isn't in it.
fn into_lane(e: &Entity<Extras>, lane: &PenTab, id: &str, cx: &mut App) {
    let name = lane.name.clone();
    let lane = lane.clone();
    e.update(cx, |e, cx| {
        if let Some(t) = e.board.tasks.get(id).cloned()
            && !pens::in_tab(&lane, &t.host_id, &t)
        {
            e.move_to_pen(vec![t], Some(name), cx);
        }
    });
}

/// A row's header (`LaneHeader`): its chevron, the pen's fence, name and count, which collapse or open it, and its New
/// task. A task dropped on it goes in its pen, in the column it's in.
fn header(
    e: &Entity<Extras>,
    lane: &PenTab,
    count: usize,
    open: bool,
    can_add: bool,
    narrow: bool,
) -> impl IntoElement {
    let title = if open {
        format!("Collapse the {} pen's row", lane.name)
    } else {
        format!("Show the {} pen's tasks", lane.name)
    };
    let (toggle, add, drop) = (e.clone(), e.clone(), e.clone());
    let (key, name, dropped) = (lane.key.clone(), lane.name.clone(), lane.clone());
    div()
        .id(SharedString::from(format!("lane-{}", lane.key)))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .rounded(px(6.))
        .pr(px(4.))
        .drag_over::<DraggedTask>(|s, _, _, _| s.bg(alpha(theme::accent(), 0.15)))
        .on_drop(move |d: &DraggedTask, _, cx| into_lane(&drop, &dropped, &d.id, cx))
        .child(
            div()
                .id(SharedString::from(format!("lane-toggle-{}", lane.key)))
                .child(huntaway_a11y::open(
                    Node::new(Role::Button).expanded(open).title(title.clone()),
                ))
                .tooltip(huntaway_widgets::tooltip::text(title))
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .py(px(2.))
                .pr(px(4.))
                .cursor_pointer()
                .child(icon(
                    if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    14.,
                    theme::faint(),
                ))
                .child(icon(Icon::Fence, 13., pens::pen_rgb(lane.color).0))
                .child(
                    div()
                        .truncate()
                        .text_px(13.)
                        .line_height(px(19.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(lane.name.clone())
                        .a11y(Node::new(Role::Heading(2)).text(lane.name.clone())),
                )
                .child(
                    div()
                        .text_px(12.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(count.to_string())),
                )
                .on_click(move |_, _, cx| {
                    let key = key.clone();
                    toggle.update(cx, |e, cx| e.toggle_lane(&key, cx))
                }),
        )
        .when(can_add, |d| {
            d.child(
                small_button(
                    format!("lane-new-{name}").into(),
                    "plus",
                    format!("New task in the {name} pen"),
                )
                .when(narrow, |d| d.size(px(36.)))
                .on_click(move |_, window, cx| {
                    let opened = crate::new_task::Opened {
                        project: None,
                        store: add.read(cx).store.clone(),
                        group: None,
                    };
                    crate::extras::open_new_task_in(
                        &add,
                        ws(Status::Todo),
                        opened,
                        Some(name.clone()),
                        window,
                        cx,
                    )
                }),
            )
        })
        .a11y(
            Node::new(Role::Generic)
                .key(format!("lane-header:{}", lane.key))
                .attr("data-pen-lane", lane.name.clone()),
        )
}

/// Whether the task being dragged is over `lane`'s cell of column `s`.
fn over(b: &TaskBoard, e: &Entity<Extras>, lane: &PenTab, s: Status, cx: &App) -> bool {
    b.drop_target.as_ref().is_some_and(|t| t.status == s)
        && e.read(cx).lane_over.as_deref() == Some(&lane.key)
}

/// `lane`'s cell of column `s`, whose tasks are `ids`: one dropped in it goes to the column and in the row's pen.
fn cell(
    e: &Entity<Extras>,
    lane: &PenTab,
    s: Status,
    ids: Vec<String>,
    cx: &mut Context<TaskBoard>,
) -> gpui::Stateful<gpui::Div> {
    let (drop_e, drop_lane, over_e, over_key) =
        (e.clone(), lane.clone(), e.clone(), lane.key.clone());
    div()
        .id(SharedString::from(format!(
            "lane-{}-{}",
            lane.key,
            s.as_str()
        )))
        .on_drag_move(
            cx.listener(move |b, ev: &DragMoveEvent<DraggedTask>, _, cx| {
                if ev.bounds.contains(&ev.event.position) {
                    let key = over_key.clone();
                    over_e.update(cx, |e, _| e.lane_over = Some(key));
                    b.drag_over(s, &ids, ev.event.position.y, cx);
                }
            }),
        )
        .on_drop(cx.listener(move |b, d: &DraggedTask, _, cx| {
            // Into the row's pen first, so the move to the column keeps it.
            into_lane(&drop_e, &drop_lane, &d.id, cx);
            b.dropped(d, s, cx);
        }))
}

/// A cell's tasks, with the line where the one being dragged would go.
fn cell_cards(
    b: &TaskBoard,
    e: &Entity<Extras>,
    lane: &PenTab,
    s: Status,
    mine: &[&HTask],
    env: &CardEnv,
    cx: &App,
) -> Vec<AnyElement> {
    let here = b.drop_target.as_ref().filter(|_| over(b, e, lane, s, cx));
    let line = || {
        div()
            .flex_none()
            .h(px(2.))
            .rounded_full()
            .bg(crate::board::status_color(s))
    };
    mine.iter()
        .map(|t| {
            let before = here.is_some_and(|h| h.before.as_deref() == Some(t.id.as_str()));
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(8.))
                .when(before, |d| d.child(line()))
                .child(card::task_card(t, env, false))
                .into_any_element()
        })
        .chain(
            here.filter(|h| h.before.is_none())
                .map(|_| line().into_any_element()),
        )
        .collect()
}

/// The narrow layout's column `s` in rows of pens (`NarrowColumns`' `lanes`): its tasks under their pens' headers.
pub fn narrow_lanes(
    b: &TaskBoard,
    e: &Entity<Extras>,
    lanes: &Lanes,
    tasks: &BoardTasks,
    env: &CardEnv,
    s: Status,
    cx: &mut Context<TaskBoard>,
) -> Vec<AnyElement> {
    if lanes.tabs.is_empty() {
        return vec![no_lanes(lanes.empty).into_any_element()];
    }
    let can_add = b.can_add(tasks, cx);
    lanes
        .tabs
        .iter()
        .map(|lane| {
            let open = !lanes.collapsed.contains(&lane.key);
            let mine: Vec<&HTask> = tasks.shown(s).iter().filter(|t| in_lane(lane, t)).collect();
            let ids = mine.iter().map(|t| t.id.clone()).collect();
            cell(e, lane, s, ids, cx)
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .child(header(e, lane, mine.len(), open, can_add, true)),
                )
                .when(open, |d| {
                    d.children(cell_cards(b, e, lane, s, &mine, env, cx))
                })
                .a11y(
                    Node::new(Role::Region)
                        .key(format!("lane:{}", lane.key))
                        .name(format!("The {} pen", lane.name)),
                )
                .into_any_element()
        })
        .collect()
}

/// How tall the columns' headers are over the rows, with the padding round them.
const HEADERS: f32 = 56.;

/// The kanban board in rows of pens (`KanbanLanes`): the columns' headers, then a row for each pen with a cell in each
/// column. Ready for merge is a label in the board's header, as on the board without rows.
pub fn kanban_lanes(
    b: &TaskBoard,
    e: &Entity<Extras>,
    lanes: &Lanes,
    tasks: &BoardTasks,
    env: &CardEnv,
    cx: &mut Context<TaskBoard>,
) -> AnyElement {
    let can_add = b.can_add(tasks, cx);
    let backlog_open = b.backlog_open(cx);
    let statuses: Vec<Status> = tasks
        .shown_statuses
        .iter()
        .copied()
        .filter(|s| *s != Status::ReadyForMerge)
        .collect();
    let strip = |s: Status| model::as_strip(s, tasks.shown(s).len(), backlog_open);
    // The narrowest the columns go, with the gaps between them and the padding beside them.
    let width = statuses
        .iter()
        .map(|s| if strip(*s) { 40. } else { 240. } + 12.)
        .sum::<f32>()
        + 20.;
    let mut env = env.clone();
    env.wide = false;
    let headers: Vec<AnyElement> = statuses
        .iter()
        .map(|&s| {
            if strip(s) {
                let (action, title) = model::strip_action(s, tasks.shown(s).len(), can_add);
                let clickable = action != model::StripAction::Nothing;
                div()
                    .id(SharedString::from(format!("lane-strip-{}", s.as_str())))
                    .child(huntaway_a11y::open(
                        Node::new(if clickable {
                            Role::Button
                        } else {
                            Role::Generic
                        })
                        .title(title.clone()),
                    ))
                    .tooltip(huntaway_widgets::tooltip::text(title))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .h(px(36.))
                    .w(px(40.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(alpha(theme::line(), 0.7))
                    .bg(alpha(theme::panel(), 0.5))
                    .when(clickable, |d| {
                        d.cursor_pointer()
                            .hover(|st| st.bg(alpha(theme::raised(), 0.4)))
                            .on_click(cx.listener(move |b, _, window, cx| match action {
                                model::StripAction::OpenBacklog => b.toggle_backlog(cx),
                                model::StripAction::NewTask => b.new_task_in(s, window, cx),
                                model::StripAction::Nothing => {}
                            }))
                    })
                    .child(status_icon(ws(s), 14))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(8.))
                    .h(px(36.))
                    .w(px(240.))
                    .min_w(px(240.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(alpha(theme::line(), 0.7))
                    .bg(alpha(theme::panel(), 0.5))
                    .px(px(12.))
                    .child(status_icon(ws(s), 14))
                    .child(
                        div()
                            .text_px(12.5)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(huntaway_a11y::text(model::status_label(s))),
                    )
                    .child(
                        div()
                            .text_px(12.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(tasks.shown(s).len().to_string())),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .when(can_add && model::can_add(s), |d| {
                                d.child(
                                    small_button(
                                        format!("lanes-new-{}", s.as_str()).into(),
                                        "plus",
                                        format!("New task in {}", model::status_label(s)),
                                    )
                                    .on_click(cx.listener(
                                        move |b, _, window, cx| b.new_task_in(s, window, cx),
                                    )),
                                )
                            })
                            .when(s == Status::Backlog, |d| {
                                d.child(
                                    small_button(
                                        "lanes-collapse-backlog".into(),
                                        "chevron-left",
                                        "Collapse the backlog".into(),
                                    )
                                    .on_click(cx.listener(|b, _, _, cx| b.toggle_backlog(cx))),
                                )
                            }),
                    )
                    .into_any_element()
            }
        })
        .collect();
    let scrolled = b.lanes_scroll.offset();
    let rows: Vec<_> = lanes
        .tabs
        .iter()
        .map(|lane| {
            let open = !lanes.collapsed.contains(&lane.key);
            let count: usize = statuses
                .iter()
                .map(|s| tasks.shown(*s).iter().filter(|t| in_lane(lane, t)).count())
                .sum();
            let cells = statuses.iter().map(|&s| {
                let mine: Vec<&HTask> =
                    tasks.shown(s).iter().filter(|t| in_lane(lane, t)).collect();
                let ids: Vec<String> = mine.iter().map(|t| t.id.clone()).collect();
                let cell = cell(e, lane, s, ids, cx)
                    .rounded(px(12.))
                    .border_1()
                    .map(|d| {
                        if over(b, e, lane, s, cx) {
                            d.border_color(alpha(theme::accent(), 0.4))
                                .bg(alpha(theme::accent(), 0.03))
                        } else {
                            d.border_color(alpha(theme::line(), 0.7))
                                .bg(alpha(theme::panel(), 0.5))
                        }
                    });
                if strip(s) {
                    let title = format!("In {}: {}", model::status_label(s), mine.len());
                    cell.child(huntaway_a11y::open(
                        Node::new(Role::Region)
                            .key(format!("cell:{}", s.as_str()))
                            .attr("data-status", s.as_str())
                            .title(title.clone()),
                    ))
                    .tooltip(huntaway_widgets::tooltip::text(title))
                    .flex()
                    .flex_none()
                    .justify_center()
                    .w(px(40.))
                    .min_w(px(40.))
                    .pt(px(8.))
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(mine.len().to_string()))
                    .into_any_element()
                } else {
                    cell.child(huntaway_a11y::open(
                        Node::new(Role::Region)
                            .key(format!("cell:{}", s.as_str()))
                            .attr("data-status", s.as_str()),
                    ))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap(px(8.))
                    .min_h(px(56.))
                    .w(px(240.))
                    .min_w(px(240.))
                    .p(px(8.))
                    .children(cell_cards(b, e, lane, s, &mine, &env, cx))
                    .into_any_element()
                }
            });
            div()
                .flex()
                .flex_col()
                .flex_none()
                .mt(px(12.))
                .child(
                    // Stays in view as the board scrolls sideways.
                    div()
                        .flex()
                        .relative()
                        .left(-scrolled.x)
                        .child(header(e, lane, count, open, can_add, false)),
                )
                .when(open, |d| {
                    d.child(div().mt(px(6.)).flex().gap(px(12.)).children(cells))
                })
                .a11y(
                    Node::new(Role::Region)
                        .key(format!("lane:{}", lane.key))
                        .name(format!("The {} pen", lane.name)),
                )
        })
        .collect();
    div()
        .id("kanban-lanes")
        .child(huntaway_a11y::open(
            Node::new(Role::Generic).scroll_handle(&b.lanes_scroll),
        ))
        .flex_1()
        .min_h_0()
        .overflow_scroll()
        .track_scroll(&b.lanes_scroll)
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|b, _, _, cx| {
                b.dragging = None;
                b.drag_left(cx);
            }),
        )
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .w_full()
                .min_w(px(width))
                .px(px(16.))
                .pt(px(HEADERS))
                .pb(px(16.))
                .when(lanes.tabs.is_empty(), |d| d.child(no_lanes(lanes.empty)))
                .children(rows)
                // Over the rows, which scroll under them.
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(-scrolled.y)
                        .h(px(HEADERS))
                        .flex()
                        .gap(px(12.))
                        .px(px(16.))
                        .pt(px(16.))
                        .pb(px(4.))
                        .bg(theme::bg())
                        .block_mouse_except_scroll()
                        .children(headers),
                ),
        )
        .child(huntaway_a11y::close_scroller())
        .into_any_element()
}

fn no_lanes(text: &'static str) -> impl IntoElement {
    div()
        .px(px(16.))
        .py(px(48.))
        .text_center()
        .text_px(12.5)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(text))
}

/// The list view in rows of pens (`ListLanes`): a section for each, of its tasks in the order of the statuses.
pub fn list_lanes(
    b: &TaskBoard,
    e: &Entity<Extras>,
    lanes: &Lanes,
    tasks: &BoardTasks,
    env: &CardEnv,
    cx: &mut Context<TaskBoard>,
) -> AnyElement {
    let can_add = b.can_add(tasks, cx);
    let mut env = env.clone();
    env.wide = true;
    let shown: Vec<HTask> = tasks
        .shown_statuses
        .iter()
        .flat_map(|s| tasks.shown(*s).iter().cloned())
        .collect();
    let sections = lanes.tabs.iter().map(|lane| {
        let items: Vec<&HTask> = shown.iter().filter(|t| in_lane(lane, t)).collect();
        let open = !lanes.collapsed.contains(&lane.key);
        let (drop_e, drop_lane) = (e.clone(), lane.clone());
        div()
            .id(SharedString::from(format!("list-lane-{}", lane.key)))
            .flex()
            .flex_col()
            .flex_none()
            .on_drop(move |d: &DraggedTask, _, cx| into_lane(&drop_e, &drop_lane, &d.id, cx))
            .child(div().mb(px(8.)).flex().child(header(
                e,
                lane,
                items.len(),
                open,
                can_add,
                env.narrow,
            )))
            .when(open, |d| {
                if items.is_empty() {
                    d.child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_dashed()
                            .border_color(theme::line())
                            .px(px(16.))
                            .py(px(16.))
                            .text_center()
                            .text_px(12.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(
                                "No tasks: drop one here to put it in the pen",
                            )),
                    )
                } else {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(theme::line())
                            .children(items.iter().enumerate().map(|(i, t)| {
                                div()
                                    .when(i > 0, |d| d.border_t_1().border_color(theme::line()))
                                    .child(card::task_row(t, &env))
                            })),
                    )
                }
            })
            .a11y(
                Node::new(Role::Region)
                    .key(format!("lane:{}", lane.key))
                    .name(format!("The {} pen", lane.name)),
            )
    });
    div()
        .id("list-lanes")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(20.))
        .p(px(if env.narrow { 12. } else { 24. }))
        .when(lanes.tabs.is_empty(), |d| d.child(no_lanes(lanes.empty)))
        .children(sections)
        .into_any_element()
}

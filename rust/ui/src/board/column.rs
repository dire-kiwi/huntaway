//! The kanban board's columns (taskBoard/Columns.tsx, Cards.tsx, DropColumn.tsx): a column for each status but Ready
//! for merge, which is a label in the header; Backlog closed and the empty To do and Needs attention drawn as strips;
//! where a dragged card would go; and the narrow layout's one column at a time, picked by its tab.
//! Stacks gathered into one card take their levels' places in [`cards`]; the pens' rows (lanes.rs) replace [`kanban`] in
//! a pen view.

use gpui::{
    AnyElement, App, Context, DragMoveEvent, FontWeight, IntoElement, ParentElement, ScrollEvent,
    ScrollHandle, ScrollSource, SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_protocol::domain::Status;
use huntaway_widgets::status::status_icon;
use huntaway_widgets::text::sized_text;
use huntaway_widgets::theme::{self, alpha};

use super::card::{self, CardEnv, DraggedTask};
use super::{TaskBoard, status_color};
use crate::model::{self, BoardTasks, HTask, SortKey, StripAction, ws};
use crate::parts::{icon, text, vertical_text};
use crate::stacks::card::DraggedStack;
use huntaway_a11y::{A11yExt as _, Node, Role};

/// What a column with nothing to show says (`emptyText`).
fn empty_text(tasks: &BoardTasks, s: Status, narrow: bool) -> &'static str {
    let gathered = |t: &HTask| {
        tasks
            .stacks
            .as_ref()
            .is_some_and(|st| st.gathered.contains(&t.id))
    };
    if tasks.column(s).iter().any(|t| !gathered(t)) {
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
    let here = b.drop_target.as_ref().filter(|t| t.status == s);
    let stacks = tasks.stacks.as_ref();
    let empty = tasks.count(s) == 0;
    let line = |t: &HTask| {
        here.is_some_and(|h| h.before.as_deref() == Some(t.id.as_str()))
            .then(|| drop_line(s))
    };
    let card_of = |t: &HTask| {
        div()
            .flex()
            .flex_col()
            .children(line(t))
            .child(card::task_card(t, env, false))
    };
    let extras = b.extras(cx);
    // The pens' labels and a spread stack's tab (extras.rs).
    let card = |t: &HTask| match &extras {
        Some(e) => {
            let tab = stacks
                .and_then(|st| st.spread.get(&t.id))
                .map(|stack| crate::stacks::card::stack_tab(e, stack, &t.id));
            let label = if e.read(cx).pen_tab.is_empty() || !e.read(cx).on_profile_board() {
                crate::pens::card_label(e, &t.id, cx)
            } else {
                None
            };
            div()
                .flex()
                .flex_col()
                .flex_none()
                .relative()
                .when(tab.is_some(), |d| d.pt(px(10.)))
                .children(label)
                .child(card_of(t))
                .children(tab)
                .into_any_element()
        }
        None => card_of(t).into_any_element(),
    };
    let mut out: Vec<AnyElement> = vec![];
    if let Some(why) = b.stack_refused(s, cx) {
        out.push(
            div()
                .child(huntaway_a11y::open(Node::new(Role::Status)))
                .flex_none()
                .rounded(px(6.))
                .border_1()
                .border_dashed()
                .border_color(alpha(theme::status(ws(Status::NeedsAttention)), 0.4))
                .px(px(8.))
                .py(px(6.))
                .text_size(px(12.))
                .line_height(px(16.5))
                .text_color(alpha(theme::tw::amber_200(), 0.9))
                .child(huntaway_a11y::text(why))
                .into_any_element(),
        );
    }
    match (stacks, &extras) {
        (Some(st), Some(e)) => {
            for entry in st.entries.get(&s).into_iter().flatten() {
                out.push(match &entry.stack {
                    Some(g) => div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .children(line(&entry.task))
                        .child(crate::stacks::card::stack_card(e, g, &entry.task, env))
                        .into_any_element(),
                    None => card(&entry.task),
                });
            }
        }
        _ => out.extend(tasks.shown(s).iter().map(card)),
    }
    if b.sort(cx) == SortKey::Manual
        && b.drag_stack.is_none()
        && here.is_some_and(|h| h.before.is_none())
    {
        out.push(drop_line(s));
    }
    if empty {
        out.push(
            div()
                .px(px(8.))
                .py(px(24.))
                .text_center()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(theme::faint())
                .child(huntaway_a11y::text(empty_text(tasks, s, env.narrow)))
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
                .child(huntaway_a11y::text(format!(
                    "{} archived",
                    tasks.shown_archived.len()
                )))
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
                // A bin's popover over the column takes the drag there.
                if e.bounds.contains(&e.event.position) && !b.over_bin(e.event.position) {
                    b.drag_over(s, &ids, e.event.position.y, cx);
                } else if b.drop_target.as_ref().is_some_and(|t| t.status == s) {
                    b.drag_left(cx);
                }
            }),
        )
        .on_drop(cx.listener(move |b, d: &DraggedTask, _, cx| b.dropped(d, s, cx)))
        // A gathered stack doesn't go in a column: it says why over it.
        .on_drag_move(
            cx.listener(move |b, e: &DragMoveEvent<DraggedStack>, _, cx| {
                if e.bounds.contains(&e.event.position) && !b.over_bin(e.event.position) {
                    let key = e.drag(cx).key.clone();
                    b.drag_stack_over(&key, s, cx);
                } else if b.drop_target.as_ref().is_some_and(|t| t.status == s) {
                    b.drag_left(cx);
                }
            }),
        )
}

/// A column's node: a `section` with its `data-status`, as `DropColumn` is.
fn column_node(s: Status) -> Node {
    Node::new(Role::Region)
        .key(format!("column:{}", s.as_str()))
        .attr("data-status", s.as_str())
}

/// A small square icon button (`IconButton` with `h-6 w-6`), named by its `title`.
pub fn small_button(id: SharedString, name: &str, title: String) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .child(huntaway_a11y::open(
            Node::new(Role::Button).title(title.clone()),
        ))
        .tooltip(huntaway_widgets::tooltip::text(title))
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

/// A plain wheel scrolls the board sideways when it overflows, unless the column's list under the pointer can scroll
/// that way (`onKanbanWheel`); with Shift it does either way, as a browser scrolls.
fn on_wheel(
    e: &ScrollEvent,
    board: &ScrollHandle,
    lists: &[ScrollHandle],
    view: gpui::EntityId,
    cx: &mut App,
) {
    let delta = e.delta.pixel_delta(px(16.));
    if e.source != ScrollSource::Pointer
        || e.modifiers.control
        || delta.y == px(0.)
        || delta.x.abs() >= delta.y.abs()
        || board.max_offset().x <= px(0.)
    {
        return;
    }
    // The list under the pointer had the event first: where it was before it.
    let scrolls = |list: &ScrollHandle| {
        let was = list.offset().y - delta.y;
        if delta.y > px(0.) {
            was < px(0.)
        } else {
            -was < list.max_offset().y - px(1.)
        }
    };
    if !e.modifiers.shift
        && lists
            .iter()
            .any(|l| l.bounds().contains(&e.position) && scrolls(l))
    {
        return;
    }
    let mut at = board.offset();
    at.x = (at.x + delta.y).clamp(-board.max_offset().x, px(0.));
    board.set_offset(at);
    cx.notify(view);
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
        .map(|s| model::as_strip(*s, tasks.count(*s), backlog_open))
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
    // The row's width when the columns don't fit: GPUI's scroller measures its own children, not what overflows
    // them, so the row is as wide as its columns (React's row overflows its `min-w-full`, which the page scrolls).
    let row_w = 32.
        + 40. * strips.iter().filter(|s| **s).count() as f32
        + 12. * (statuses.len().saturating_sub(1)) as f32
        + column_w * full;
    let overflows = row_w > width + 0.5;
    let mut env = env.clone();
    // The column's border, its list's padding, the card's border and padding.
    env.wide = column_w - 2. - 16. - 2. - 24. >= 254.;
    let can_add_tasks = b.can_add(tasks, cx);
    let columns: Vec<AnyElement> = statuses
        .iter()
        .zip(&strips)
        .map(|(&s, &strip)| {
            let count = tasks.count(s);
            let ids: Vec<String> = tasks.cards(s).iter().map(|t| t.id.clone()).collect();
            let hot = b.over_column(s, cx);
            let id = SharedString::from(format!("column-{}", s.as_str()));
            if strip {
                let (action, title) = model::strip_action(s, count, can_add_tasks);
                drop_column(id, s, ids, hot, cx)
                    .w(px(40.))
                    .min_w(px(40.))
                    .flex_none()
                    .child(strip_inside(s, count, action, title, cx))
                    .a11y(column_node(s))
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
                            .child(
                                // `<span className="font-medium">`, which checks find the column's name by.
                                text(12.5, 18.75).child(
                                    model::status_label(s).a11y(
                                        huntaway_a11y::text_node(model::status_label(s))
                                            .attr("class", "font-medium"),
                                    ),
                                ),
                            )
                            .child(
                                text(12., 18.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(count.to_string())),
                            )
                            .child(
                                div()
                                    .ml_auto()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .when(can_add_tasks && model::can_add(s), |d| {
                                        d.child(
                                            small_button(
                                                format!("new-in-{}", s.as_str()).into(),
                                                "plus",
                                                format!("New task in {}", model::status_label(s)),
                                            )
                                            .on_click(
                                                cx.listener(move |b, _, window, cx| {
                                                    b.new_task_in(s, window, cx)
                                                }),
                                            ),
                                        )
                                    })
                                    .when(s == Status::Backlog, |d| {
                                        d.child(
                                            small_button(
                                                "collapse-backlog".into(),
                                                "chevron-left",
                                                "Collapse the backlog".into(),
                                            )
                                            .on_click(
                                                cx.listener(|b, _, _, cx| b.toggle_backlog(cx)),
                                            ),
                                        )
                                    }),
                            ),
                    )
                    .child({
                        let scroll = b.column_scroll(s);
                        div()
                            .id(SharedString::from(format!("cards-{}", s.as_str())))
                            .track_scroll(&scroll)
                            .child(huntaway_a11y::open(
                                Node::new(Role::Generic)
                                    .attr("class", "overflow-y-auto")
                                    .scroll_handle(&scroll),
                            ))
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .gap(px(8.))
                            .px(px(8.))
                            .pt(px(1.))
                            .pb(px(12.))
                            .children(cards(b, tasks, &env, s, cx))
                            .child(huntaway_a11y::close_scroller())
                    })
                    .a11y(column_node(s))
                    .into_any_element()
            }
        })
        .collect();
    let lists: Vec<ScrollHandle> = statuses
        .iter()
        .zip(&strips)
        .filter(|(_, strip)| !**strip)
        .map(|(s, _)| b.column_scroll(*s))
        .collect();
    let (board, view) = (b.kanban_scroll.clone(), cx.entity_id());
    div()
        .id("kanban")
        .child(huntaway_a11y::open(
            Node::new(Role::Generic)
                .attr("class", "overflow-x-auto")
                .scroll_handle(&b.kanban_scroll),
        ))
        .flex_1()
        .min_h_0()
        .overflow_x_scroll()
        // Sideways by what's scrolled sideways alone: a wheel's up and down is `on_wheel`'s.
        .restrict_scroll_to_axis()
        .track_scroll(&b.kanban_scroll)
        .on_scroll(move |e, _, cx| on_wheel(e, &board, &lists, view, cx))
        .on_mouse_up(
            gpui::MouseButton::Left,
            cx.listener(|b, _, _, cx| {
                b.dragging = None;
                b.drag_stack = None;
                b.drag_left(cx);
            }),
        )
        .child(
            div()
                .flex()
                .h_full()
                .min_w_full()
                .when(overflows, |d| d.flex_none().w(px(row_w)))
                .gap(px(12.))
                .p(px(16.))
                .children(columns),
        )
        .child(huntaway_a11y::close_scroller())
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
        .child(huntaway_a11y::open(
            Node::new(if clickable {
                Role::Button
            } else {
                Role::Generic
            })
            .title(title.clone()),
        ))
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
                .on_click(cx.listener(move |b, _, window, cx| {
                    if action == StripAction::OpenBacklog {
                        b.toggle_backlog(cx);
                    }
                    if action == StripAction::NewTask {
                        b.new_task_in(s, window, cx);
                    }
                }))
        })
        .child(status_icon(ws(s), 14))
        .child(
            text(12., 18.)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(count.to_string())),
        )
        .child(
            vertical_text(model::status_label(s), theme::muted())
                .a11y(huntaway_a11y::text_node(model::status_label(s))),
        )
}

/// The narrow layout's board: one column at a time, picked by its tab above it (`NarrowColumns`).
pub fn narrow_columns(
    b: &TaskBoard,
    tasks: &BoardTasks,
    lanes: Option<&(gpui::Entity<crate::extras::Extras>, crate::lanes::Lanes)>,
    env: &CardEnv,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let shown = b.narrow_column(tasks, cx);
    let at = tasks
        .shown_statuses
        .iter()
        .position(|s| *s == shown)
        .unwrap_or(0);
    // The picked column's tab into view as the column changes, not every frame (the tabs scroll on their own).
    // Until the tabs have been laid out once there's nowhere to scroll to: asked again on the next frame.
    if b.tabs_at.get() != Some(shown) {
        // The tabs' first child is their mirror node's marker.
        b.tabs_scroll.scroll_to_item(at + 1);
        if b.tabs_scroll.bounds_for_item(at + 1).is_some() {
            b.tabs_at.set(Some(shown));
        } else {
            cx.notify();
        }
    }
    let can_add_tasks = b.can_add(tasks, cx);
    let ids: Vec<String> = tasks.cards(shown).iter().map(|t| t.id.clone()).collect();
    let mut env = env.clone();
    env.wide = true;
    let statuses = tasks.shown_statuses.clone();
    let width = f32::from(window.viewport_size().width);
    // The mirror's columns scroll sideways as React's (`NarrowColumns`), a column a screen wide, the one shown in
    // view: scrolled there from the page (a swipe), the column it settles on is picked.
    let columns_node = {
        let view = cx.entity().downgrade();
        let list = statuses.clone();
        Node::new(Role::Generic)
            .key("narrow-columns")
            .scroller(at as f32 * width, 0., statuses.len() as f32 * width, 0.)
            .smooth()
            .handler(move |r, _, cx| {
                let huntaway_a11y::Request::Scroll { x, .. } = r else {
                    return;
                };
                let i = (x / width).round();
                if (x - i * width).abs() > 2. {
                    return;
                }
                if let Some(&s) = list.get(i as usize)
                    && s != shown
                {
                    let _ = view.update(cx, |b, cx| b.pick_column(s, cx));
                }
            })
    };
    // While a swipe is under way, the column follows the finger across (not past the first or the last).
    let swiped = b
        .swipe
        .filter(|(x, y)| x.abs() > y.abs())
        .map_or(0., |(x, _)| {
            let first = at == 0 && x > 0.;
            let last = at + 1 == statuses.len() && x < 0.;
            if first || last { x / 3. } else { x }
        });
    div()
        .id("narrow-columns")
        .on_scroll(cx.listener(move |b, e: &gpui::ScrollEvent, _, cx| {
            b.swipe_columns(e, &statuses, shown, width, cx)
        }))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(
            div()
                .id("column-tabs")
                .child(huntaway_a11y::open(
                    Node::new(Role::TabList)
                        .name("Columns")
                        .scroll_handle(&b.tabs_scroll),
                ))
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
                        .child(huntaway_a11y::open(Node::new(Role::Tab).selected(on)))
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
                        .child(sized_text(
                            window,
                            model::status_label(s),
                            theme::SANS,
                            12.5,
                            FontWeight::NORMAL,
                        ))
                        .child(
                            sized_text(
                                window,
                                tasks.count(s).to_string(),
                                theme::SANS,
                                12.5,
                                FontWeight::NORMAL,
                            )
                            .text_color(theme::faint()),
                        )
                        .on_click(cx.listener(move |b, _, _, cx| b.pick_column(s, cx)))
                }))
                .child(huntaway_a11y::close_scroller()),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id(SharedString::from(format!("panel-{}", shown.as_str())))
                        .child(huntaway_a11y::open(
                            Node::new(Role::TabPanel)
                                .key(format!("panel:{}", shown.as_str()))
                                .name(model::status_label(shown)),
                        ))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap(px(if lanes.is_some() { 16. } else { 8. }))
                        .px(px(12.))
                        .pt(px(12.))
                        .pb(px(24.))
                        // In rows of pens, each row takes what's dropped on it.
                        .when(lanes.is_none(), |d| {
                            d.on_drag_move(cx.listener(
                                move |b, e: &DragMoveEvent<DraggedTask>, _, cx| {
                                    if e.bounds.contains(&e.event.position) {
                                        b.drag_over(shown, &ids, e.event.position.y, cx);
                                    }
                                },
                            ))
                            .on_drop(
                                cx.listener(move |b, d: &DraggedTask, _, cx| {
                                    b.dropped(d, shown, cx)
                                }),
                            )
                        })
                        .relative()
                        .left(px(swiped))
                        .children(match lanes {
                            Some((e, l)) => {
                                crate::lanes::narrow_lanes(b, e, l, tasks, &env, shown, cx)
                            }
                            None => cards(b, tasks, &env, shown, cx),
                        })
                        .when(can_add_tasks && model::can_add(shown), |d| {
                            d.child(
                                div()
                                    .id("new-in-column")
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |b, _, window, cx| {
                                        b.new_task_in(shown, window, cx)
                                    }))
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
                                    .child(huntaway_a11y::text(format!(
                                        "New task in {}",
                                        model::status_label(shown)
                                    ))),
                            )
                        }),
                )
                .a11y(columns_node),
        )
}

//! The board's controls (board/BoardControls.tsx, taskBoard/ViewToggle.tsx, Bin.tsx, ReminderBin.tsx, MergeQueue.tsx):
//! the Reminders and Ready for merge bins with their popovers, the search field and the tasks it finds, Filter and its
//! menu, Sort, the view switch, and the filter bar under the header (where the search, Filter and Sort go on a board
//! too narrow for them in its header: React's flex-wrap row).

use gpui::{
    AnyElement, Context, Div, Hsla, IntoElement, ParentElement, SharedString, Styled, StyledText,
    TextRun, Window, div, font, prelude::*, px,
};
use huntaway_protocol::domain::Status;
use huntaway_widgets::popover::{Measured, float};
use huntaway_widgets::status::status_icon;
use huntaway_widgets::theme::{self, alpha, white};

use super::card::{self, CardEnv, DraggedTask};
use super::{BinShown, TaskBoard};
use crate::model::{self, BoardQuery, BoardTasks, FLAGS, KINDS, SortKey, VIEWS, View, ws};
use crate::parts::{icon, text};
use crate::stacks::card::DraggedStack;
use huntaway_a11y::A11yExt as _;

/// A control's words (`text-xs`), as wide as Chromium makes them.
pub fn label(window: &Window, s: impl Into<SharedString>) -> Div {
    huntaway_widgets::text::sized_text(window, s, theme::SANS, 12., gpui::FontWeight::NORMAL)
}

/// A button of the controls (`BUTTON`, `BUTTON_STATE`): lit while it's set or open; `title` is its tooltip.
fn button(
    id: &'static str,
    lit: bool,
    narrow: bool,
    node: huntaway_a11y::Node,
) -> gpui::Stateful<Div> {
    div()
        .child(huntaway_a11y::open(node))
        .id(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(if narrow { 32. } else { 28. }))
        .px(px(8.))
        .rounded(px(6.))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.))
        .line_height(px(16.))
        .map(|d| {
            if lit {
                d.border_color(alpha(theme::accent(), 0.5))
                    .bg(alpha(theme::accent(), 0.1))
                    .text_color(theme::fg())
            } else {
                d.border_color(theme::line())
                    .text_color(theme::muted())
                    .hover(|s| s.text_color(theme::fg()))
            }
        })
}

/// The controls in the header: the bins on the kanban board, the search, Filter and Sort where there's room, and the
/// view switch.
#[allow(clippy::too_many_arguments)]
pub fn controls(
    b: &TaskBoard,
    tasks: &BoardTasks,
    env: &CardEnv,
    bins: bool,
    wide: bool,
    roomy: bool,
    window: &mut Window,
    cx: &mut Context<TaskBoard>,
) -> Vec<AnyElement> {
    let mut out = vec![];
    if bins {
        out.push(reminders_label(b, tasks, env, roomy, window, cx).into_any_element());
        if tasks.shown_statuses.contains(&Status::ReadyForMerge) {
            out.push(merge_label(b, tasks, wide, window, cx).into_any_element());
        }
    }
    if wide {
        out.extend(query_controls(b, false, window, cx));
    }
    // G2.3/G2.4 hook: the stacks' switch (StackCard.tsx's `StacksSwitch`), on the kanban board with stacks.
    if tasks.stacks.as_ref().is_some_and(|s| s.any)
        && let Some(e) = b.extras(cx)
    {
        let labelled = roomy && !env.narrow;
        out.push(crate::stacks::card::stacks_switch(
            &e, labelled, env.narrow, cx,
        ));
    }
    out.push(view_toggle(b, wide, roomy, env.narrow, window, cx).into_any_element());
    out
}

/// The search, Filter and Sort.
fn query_controls(
    b: &TaskBoard,
    narrow: bool,
    window: &mut Window,
    cx: &mut Context<TaskBoard>,
) -> Vec<AnyElement> {
    vec![
        search_box(b, narrow, window, cx).into_any_element(),
        filter_button(b, narrow, window, cx).into_any_element(),
        sort_button(b, narrow, window, cx).into_any_element(),
    ]
}

/// The search field (`SearchBox`): huntaway-editor's field, its width as the React one's (`w-36 focus:w-56
/// lg:w-48`, `lg:w-56` with text in it; the whole row in the narrow layout), with the search icon and the clear button.
fn search_box(
    b: &TaskBoard,
    narrow: bool,
    window: &mut Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let has_text = !b.search.read(cx).text().is_empty();
    let lg = f32::from(window.viewport_size().width) >= 1024.;
    let (width, focus_width) = if narrow {
        (None, None)
    } else {
        let w = match (lg, has_text) {
            (true, true) => 224.,
            (true, false) => 192.,
            (false, _) => 144.,
        };
        (Some(px(w)), Some(px(224.)))
    };
    let style = b.search.read(cx).style();
    if style.width != width || style.focus_width != focus_width {
        let mut s = style.clone();
        s.width = width;
        s.focus_width = focus_width;
        if narrow {
            s.height = Some(px(32.));
        }
        b.search.update(cx, |i, cx| i.set_style(s, cx));
    }
    let search = b.search.clone();
    div()
        .id("search-box")
        .relative()
        .flex()
        .when(narrow, |d| d.flex_1().min_w_0())
        .child(b.search_box.measure())
        .capture_action(cx.listener(|b, _: &huntaway_editor::Down, _, cx| {
            cx.stop_propagation();
            b.step_search(true, cx);
        }))
        .capture_action(cx.listener(|b, _: &huntaway_editor::Up, _, cx| {
            cx.stop_propagation();
            b.step_search(false, cx);
        }))
        .child(b.search.clone())
        .child(
            div()
                .absolute()
                .left(px(8.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .child(icon("search", 13., theme::faint())),
        )
        .when(has_text, |d| {
            d.child(
                div()
                    .absolute()
                    .right(px(4.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id("clear-search")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(20.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .child(icon("x", 12., theme::faint()))
                            // Keeps the field focused, to type another search.
                            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                                window.prevent_default()
                            })
                            .on_click(move |_, _, cx| {
                                search.update(cx, |i, cx| i.set_text("", cx));
                            }),
                    ),
            )
        })
}

fn filter_button(
    b: &TaskBoard,
    narrow: bool,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let count = b.query.count();
    let node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
        .title("Filter the board's tasks")
        .expanded(b.filter_open);
    button("filter", count > 0 || b.filter_open, narrow, node)
        .child(b.filter_button.measure_bordered(1.))
        .child(icon("list-filter", 13., theme::muted()))
        .child(label(window, "Filter"))
        .when(count > 0, |d| {
            d.child(
                div()
                    .rounded(px(4.))
                    .bg(alpha(theme::accent(), 0.25))
                    .px(px(4.))
                    .text_size(px(11.))
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(count.to_string())),
            )
        })
        .on_click(cx.listener(|b, _, window, cx| {
            b.filter_open = !b.filter_open;
            // Escape closes it (the board's keys).
            if b.filter_open {
                window.focus(&b.focus, cx);
            }
            cx.notify();
        }))
}

fn sort_button(
    b: &TaskBoard,
    narrow: bool,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let sort = b.sort(cx);
    let title = if sort == SortKey::Manual {
        "Sort the board's tasks".to_string()
    } else {
        format!(
            "Sorted by {}: dragging a task moves it to another column, not within one",
            sort.label().to_lowercase()
        )
    };
    let node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title(title);
    button("sort", sort != SortKey::Manual, narrow, node)
        .child(b.sort_button.measure_bordered(1.))
        .child(icon("arrow-up-down", 13., theme::muted()))
        .child(label(
            window,
            if sort == SortKey::Manual {
                "Sort"
            } else {
                sort.label()
            },
        ))
        .on_click(cx.listener(|b, _, window, cx| {
            if b.menu.is_some() {
                b.menu = None;
                cx.notify();
            } else {
                b.open_sort_menu(window, cx);
            }
        }))
}

/// The switch between the board's views (`ViewToggle`): every view's name on a roomy board, the current one's on a
/// wide one, only icons otherwise.
fn view_toggle(
    b: &TaskBoard,
    wide: bool,
    roomy: bool,
    narrow: bool,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let current = b.view(cx);
    div()
        .mr(px(4.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .p(px(2.))
        .children(VIEWS.iter().map(|&(v, id, label, title)| {
            let on = v == current;
            let labelled = (roomy || (wide && on)) && !narrow;
            let icon_name = match v {
                View::Board => "kanban",
                View::List => "list",
                View::Triage => "inbox",
                View::Graph => "network",
            };
            div()
                .id(SharedString::from(format!("view-{id}")))
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(if narrow { 32. } else { 24. }))
                .px(px(if roomy || (wide && on) { 8. } else { 6. }))
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(if on { theme::fg() } else { theme::muted() })
                .when(on, |d| d.bg(theme::raised()))
                .when(!on, |d| d.hover(|s| s.text_color(theme::fg())))
                .child(icon(
                    icon_name,
                    13.,
                    if on { theme::fg() } else { theme::muted() },
                ))
                .when(labelled, |d| d.child(self::label(window, label)))
                .on_click(cx.listener(move |b, _, _, cx| b.set_view(v, cx)))
                .a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                        .name(format!("{label} view"))
                        .title(title)
                        .pressed(on),
                )
        }))
}

/// A bin's label in the header (`Bin`): hovering it shows its popover, a click keeps it open, a task dropped on it
/// goes in it.
#[allow(clippy::too_many_arguments)]
fn bin_label(
    id: &'static str,
    icon_el: AnyElement,
    name: &'static str,
    title: String,
    count: usize,
    labelled: bool,
    shown: BinShown,
    tone: Hsla,
    measured: &Measured,
    dragging: bool,
    window: &Window,
) -> gpui::Stateful<Div> {
    let open = shown != BinShown::Closed;
    let mut node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
        .expanded(open)
        .name(title.clone());
    if !open {
        node = node.title(title);
    }
    let node = if id == "merge-bin" {
        node.attr("data-status", "ready_for_merge")
    } else {
        node.attr("data-bin", "reminders")
    };
    div()
        .child(huntaway_a11y::open(node))
        .id(id)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(8.))
        .rounded(px(6.))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.))
        .line_height(px(16.))
        .map(|d| {
            if open {
                d.border_color(alpha(tone, 0.6))
                    .bg(alpha(tone, 0.1))
                    .text_color(theme::fg())
            } else {
                d.border_color(theme::line())
                    .text_color(theme::muted())
                    .hover(|s| s.text_color(theme::fg()))
            }
        })
        .when(dragging, |d| {
            d.drag_over::<DraggedTask>(move |s, _, _, _| {
                s.border_color(tone)
                    .bg(alpha(tone, 0.15))
                    .text_color(theme::fg())
            })
        })
        .child(measured.measure_bordered(1.))
        .child(icon_el)
        .when(labelled, |d| d.child(label(window, name)))
        .child(
            div()
                .text_color(if count > 0 {
                    theme::fg()
                } else {
                    theme::faint()
                })
                .child(huntaway_a11y::text(count.to_string())),
        )
}

/// Whether `at` is over a bin's popover, or the gap between it and its label (its `pt-1.5`), which the pointer crosses
/// to it.
fn near(popover: &Measured, at: gpui::Point<gpui::Pixels>) -> bool {
    popover.get().is_some_and(|mut r| {
        r.origin.y -= px(8.);
        r.size.height += px(8.);
        r.contains(&at)
    })
}

fn bin_events(
    el: gpui::Stateful<Div>,
    which: fn(&mut TaskBoard) -> &mut BinShown,
    popover: fn(&TaskBoard) -> &Measured,
    cx: &mut Context<TaskBoard>,
) -> gpui::Stateful<Div> {
    el.on_hover(cx.listener(move |b, hovered: &bool, window, cx| {
        let at = window.mouse_position();
        let over_popover = near(popover(b), at);
        let s = which(b);
        if *hovered && matches!(*s, BinShown::Closed | BinShown::Dragged) {
            *s = BinShown::Hover;
        } else if !*hovered
            && matches!(*s, BinShown::Hover | BinShown::Dragged)
            && !over_popover
            // A card carried out of it keeps it drawn until the drag ends (`carrying`).
            && !cx.has_active_drag()
        {
            *s = BinShown::Closed;
        }
        cx.notify();
    }))
    // A task dragged over the label opens its popover, which closes once the drag leaves both (or ends).
    .on_drag_move(
        cx.listener(move |b, e: &gpui::DragMoveEvent<DraggedTask>, _, cx| {
            let at = e.event.position;
            let on_label = e.bounds.contains(&at);
            let over_popover = near(popover(b), at);
            let s = which(b);
            if on_label && *s == BinShown::Closed {
                *s = BinShown::Dragged;
                cx.notify();
            } else if !on_label && !over_popover && *s == BinShown::Dragged {
                *s = BinShown::Closed;
                cx.notify();
            }
        }),
    )
    .on_click(cx.listener(move |b, _, window, cx| {
        let s = which(b);
        *s = if *s == BinShown::Pinned {
            BinShown::Closed
        } else {
            BinShown::Pinned
        };
        // Pinned, Escape closes it (the board's keys).
        if *s == BinShown::Pinned {
            window.focus(&b.focus, cx);
        }
        cx.notify();
    }))
}

fn reminders_label(
    b: &TaskBoard,
    tasks: &BoardTasks,
    env: &CardEnv,
    labelled: bool,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let due = tasks
        .reminders
        .iter()
        .filter(|t| model::is_due(t, env.now))
        .count();
    let icon_el = icon(
        if due > 0 { "bell-ring" } else { "bell" },
        13.,
        if due > 0 {
            theme::tw::amber_300().into()
        } else if b.reminders_bin != BinShown::Closed {
            Hsla::from(theme::fg())
        } else {
            theme::muted().into()
        },
    )
    .into_any_element();
    let n = tasks.reminders.len();
    let title = format!(
        "Reminders: {n} task{}{}. Drop a task here to be reminded about it",
        if n == 1 { "" } else { "s" },
        if due > 0 {
            format!(", {due} due")
        } else {
            String::new()
        }
    );
    let el = bin_label(
        "reminders-bin",
        icon_el,
        "Reminders",
        title,
        n,
        labelled,
        b.reminders_bin,
        theme::tw::amber_300().into(),
        &b.reminders_button,
        b.dragging.is_some(),
        window,
    )
    .on_drop(cx.listener(|b, d: &DraggedTask, window, cx| {
        b.dragging = None;
        b.ask_reminder(&d.id, window.mouse_position(), window, cx);
    }));
    bin_events(el, |b| &mut b.reminders_bin, |b| &b.reminders_popover, cx)
}

fn merge_label(
    b: &TaskBoard,
    tasks: &BoardTasks,
    labelled: bool,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let count = tasks.count(Status::ReadyForMerge);
    let tone = Hsla::from(theme::status(ws(Status::ReadyForMerge)));
    let title = format!(
        "Ready for merge: {count} task{} merging or waiting to merge. Drop a task here to have its agent merge it",
        if count == 1 { "" } else { "s" }
    );
    let el = bin_label(
        "merge-bin",
        status_icon(ws(Status::ReadyForMerge), 13).into_any_element(),
        "Ready for merge",
        title,
        count,
        labelled,
        b.merge_bin,
        tone,
        &b.merge_button,
        b.dragging.is_some(),
        window,
    )
    .on_drop(cx.listener(|b, d: &DraggedTask, _, cx| {
        b.drop_target = None;
        b.dropped(d, Status::ReadyForMerge, cx)
    }))
    .drag_over::<DraggedStack>(move |s, _, _, _| {
        s.border_color(tone)
            .bg(alpha(tone, 0.15))
            .text_color(theme::fg())
    })
    .on_drop(cx.listener(|b, d: &DraggedStack, _, cx| b.drop_stack(d, cx)));
    // A gathered stack dragged over it opens the queue's popover too, which says why it can't go there.
    bin_events(el, |b| &mut b.merge_bin, |b| &b.merge_popover, cx).on_drag_move(cx.listener(
        |b, e: &gpui::DragMoveEvent<DraggedStack>, _, cx| {
            let at = e.event.position;
            let key = e.drag(cx).key.clone();
            if e.bounds.contains(&at) {
                if b.merge_bin == BinShown::Closed {
                    b.merge_bin = BinShown::Dragged;
                    cx.notify();
                }
                b.drag_stack_over(&key, Status::ReadyForMerge, cx);
                return;
            }
            if b.merge_bin == BinShown::Dragged && !near(&b.merge_popover, at) {
                b.merge_bin = BinShown::Closed;
                cx.notify();
            }
            // The popover says for itself while it's over it.
            if !near(&b.merge_popover, at)
                && b.drop_target
                    .as_ref()
                    .is_some_and(|t| t.status == Status::ReadyForMerge)
            {
                b.drag_left(cx);
            }
        },
    ))
}

/// What floats over the board: the search's hits, the filter menu, the bins' popovers.
pub fn overlays(
    b: &TaskBoard,
    tasks: &BoardTasks,
    env: &CardEnv,
    window: &mut Window,
    cx: &mut Context<TaskBoard>,
) -> Vec<AnyElement> {
    let mut out = vec![];
    let wide = f32::from(window.viewport_size().width) - crate::sidebar::WIDTH >= model::WIDE_BOARD
        && !env.narrow;
    let text_now = b.search.read(cx).text();
    if b.search_open
        && !model::search_words(&text_now).is_empty()
        && let Some(at) = b.search_box.get()
    {
        out.push(search_hits(b, tasks, at, wide, window, cx).into_any_element());
    }
    if b.filter_open
        && let Some(at) = b.filter_button.get()
    {
        let viewport = window.viewport_size();
        out.push(filter_menu(b, tasks, at, wide, viewport, cx).into_any_element());
    }
    let dragging = cx.has_active_drag();
    let shows = |s: BinShown| match s {
        BinShown::Closed => false,
        BinShown::Dragged => dragging,
        _ => true,
    };
    if shows(b.reminders_bin)
        && let Some(at) = b.reminders_button.get()
    {
        let list: Vec<AnyElement> = tasks
            .reminders
            .iter()
            .map(|t| card::task_card(t, env, true, vec![]).into_any_element())
            .collect();
        let empty = list.is_empty().then(|| {
            div()
                .px(px(8.))
                .py(px(24.))
                .text_center()
                .text_size(px(12.))
                .text_color(theme::faint())
                .child(huntaway_a11y::text(
                    "Drop a task here to be reminded about it: it leaves its column until then",
                ))
                .into_any_element()
        });
        out.push(
            bin_popover(
                at,
                icon("bell", 14., theme::tw::amber_300()).into_any_element(),
                "Reminders",
                tasks.reminders.len(),
                "soonest first",
                list.into_iter().chain(empty).collect(),
                &b.reminders_popover,
                window,
                cx,
                |b| &mut b.reminders_bin,
                vec![],
            )
            .into_any_element(),
        );
    }
    if shows(b.merge_bin)
        && let Some(at) = b.merge_button.get()
    {
        let list = super::column::cards(b, tasks, env, Status::ReadyForMerge, window, cx);
        out.push(
            bin_popover(
                at,
                status_icon(ws(Status::ReadyForMerge), 14).into_any_element(),
                "Ready for merge",
                tasks.count(Status::ReadyForMerge),
                "top merges first",
                list,
                &b.merge_popover,
                window,
                cx,
                |b| &mut b.merge_bin,
                tasks
                    .cards(Status::ReadyForMerge)
                    .into_iter()
                    .map(|t| t.id.clone())
                    .collect(),
            )
            .into_any_element(),
        );
    }
    out
}

/// A bin's popover under its label (`BIN_BOX` and `BinHeader`), kept inside the window.
#[allow(clippy::too_many_arguments)]
fn bin_popover(
    label: gpui::Bounds<gpui::Pixels>,
    icon_el: AnyElement,
    name: &'static str,
    count: usize,
    note: &'static str,
    list: Vec<AnyElement>,
    measured: &Measured,
    window: &Window,
    cx: &mut Context<TaskBoard>,
    which: fn(&mut TaskBoard) -> &mut BinShown,
    ids: Vec<String>,
) -> impl IntoElement {
    let reminders = name == "Reminders";
    // `section[aria-label=Reminders]`, and the queue a column of its own (`DropColumn`'s).
    let section = if reminders {
        huntaway_a11y::Node::new(huntaway_a11y::Role::Region).name("Reminders")
    } else {
        huntaway_a11y::Node::new(huntaway_a11y::Role::Region)
            .name("The merge queue")
            .attr("data-status", "ready_for_merge")
    };
    let drop_ids = ids.clone();
    let viewport = window.viewport_size();
    let w = 290.;
    let left = (f32::from(label.origin.x + label.size.width) - w)
        .min(f32::from(viewport.width) - w - 8.)
        .max(8.);
    let top = label.origin.y + label.size.height;
    let max_h = viewport.height - top - px(8.);
    gpui::deferred(
        gpui::anchored().position(gpui::point(px(left), top)).child(
            div()
                .id(SharedString::from(format!("bin-{name}")))
                .w(px(w))
                .max_h(max_h)
                .pt(px(6.))
                .flex()
                .flex_col()
                .occlude()
                .on_hover(cx.listener(move |b, hovered: &bool, _, cx| {
                    let carrying = cx.has_active_drag();
                    let s = which(b);
                    if !*hovered && *s == BinShown::Hover && !carrying {
                        *s = BinShown::Closed;
                        cx.notify();
                    }
                }))
                .on_mouse_down_out(cx.listener(move |b, e: &gpui::MouseDownEvent, _, _| {
                    let on_label = (if name == "Reminders" {
                        &b.reminders_button
                    } else {
                        &b.merge_button
                    })
                    .get()
                    .is_some_and(|r| r.contains(&e.position));
                    b.bin_press =
                        (*which(b) == BinShown::Pinned && !on_label).then_some(e.position);
                }))
                .on_mouse_up_out(
                    gpui::MouseButton::Left,
                    cx.listener(move |b, e: &gpui::MouseUpEvent, _, cx| {
                        let Some(at) = b.bin_press.take() else { return };
                        let d = e.position - at;
                        let s = which(b);
                        if *s == BinShown::Pinned && f32::from(d.x).hypot(f32::from(d.y)) < 4. {
                            *s = BinShown::Closed;
                            cx.notify();
                        }
                    }),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("bin-box-{name}")))
                        .child(huntaway_a11y::open(section))
                        // A press in it keeps the keyboard on the board (whose Escape closes it), not the page's.
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|b, _, window, cx| {
                                window.focus(&b.focus, cx);
                                window.prevent_default();
                            }),
                        )
                        .relative()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(theme::line_strong())
                        .bg(theme::panel_2())
                        .shadow(theme::shadow_xl(0.5))
                        .on_drag_move(cx.listener(
                            move |b, e: &gpui::DragMoveEvent<DraggedTask>, _, cx| {
                                if reminders {
                                    return;
                                }
                                if e.bounds.contains(&e.event.position) {
                                    b.drag_over(
                                        Status::ReadyForMerge,
                                        &ids,
                                        e.event.position.y,
                                        cx,
                                    );
                                } else if b
                                    .drop_target
                                    .as_ref()
                                    .is_some_and(|t| t.status == Status::ReadyForMerge)
                                {
                                    b.drag_left(cx);
                                }
                            },
                        ))
                        .when(!reminders, |d| {
                            d.on_drag_move(cx.listener(
                                |b, e: &gpui::DragMoveEvent<DraggedStack>, _, cx| {
                                    if e.bounds.contains(&e.event.position) {
                                        let key = e.drag(cx).key.clone();
                                        b.drag_stack_over(&key, Status::ReadyForMerge, cx);
                                    }
                                },
                            ))
                            .on_drop(cx.listener(|b, d: &DraggedStack, _, cx| b.drop_stack(d, cx)))
                        })
                        .on_drop(cx.listener({
                            let ids = drop_ids.clone();
                            move |b, d: &DraggedTask, window, cx| {
                                if reminders {
                                    b.dragging = None;
                                    b.ask_reminder(&d.id, window.mouse_position(), window, cx);
                                } else {
                                    // Where it goes, from where it's let go (a drag of one move has had no move
                                    // over the popover yet).
                                    b.drag_over(
                                        Status::ReadyForMerge,
                                        &ids,
                                        window.mouse_position().y,
                                        cx,
                                    );
                                    b.dropped(d, Status::ReadyForMerge, cx);
                                }
                            }
                        }))
                        .child(measured.measure_bordered(1.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .px(px(12.))
                                .pt(px(12.))
                                .pb(px(7.))
                                .child(icon_el)
                                .child(text(12.5, 18.75).child(huntaway_a11y::text(name)))
                                .child(
                                    text(12., 18.)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(count.to_string())),
                                )
                                .child(
                                    text(11.5, 17.25)
                                        .ml_auto()
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(note)),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("bin-list-{name}")))
                                .flex()
                                .flex_col()
                                .min_h_0()
                                .flex_1()
                                .gap(px(8.))
                                .overflow_y_scroll()
                                .px(px(8.))
                                .pt(px(1.))
                                .pb(px(12.))
                                .children(list),
                        ),
                ),
        ),
    )
    .priority(3)
}

/// `s` with the search's words marked (`<mark>`: the accent behind them, in the text's colour).
fn highlight(
    s: &str,
    words: &[String],
    base: Hsla,
    family: &'static str,
) -> huntaway_a11y::Semantic {
    let runs = model::highlighted(s, words);
    let text: String = runs.iter().map(|(t, _)| t.as_str()).collect();
    let styles = runs
        .iter()
        .map(|(t, m)| TextRun {
            len: t.len(),
            font: font(family),
            color: if *m { theme::fg().into() } else { base },
            background_color: m.then(|| alpha(theme::accent(), 0.3)),
            underline: None,
            strikethrough: None,
        })
        .collect::<Vec<_>>();
    huntaway_a11y::styled(StyledText::new(text).with_runs(styles))
}

/// The search's list of the tasks it finds, under the field (`SearchBox`'s listbox).
fn search_hits(
    b: &TaskBoard,
    tasks: &BoardTasks,
    field: gpui::Bounds<gpui::Pixels>,
    wide: bool,
    window: &Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let (hits, found) = b.hits(tasks, cx);
    let at = b.search_at(hits.len(), cx);
    let words = model::search_words(&b.search.read(cx).text());
    let many = !matches!(self_kind(b), Kind::Project);
    let w = 448f32.min(f32::from(window.viewport_size().width) - 24.);
    let marked = |s: &str, base: Hsla| highlight(s, &words, base, theme::SANS);
    let mono = |s: &str, base: Hsla| highlight(s, &words, base, theme::MONO);
    let rows: Vec<AnyElement> = hits
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let t = &h.task;
            let status = model::status_label(t.status);
            let in_name = words.iter().all(|w| {
                format!("{}\n{}", h.key, t.title)
                    .to_lowercase()
                    .contains(w.as_str())
            });
            let more = (!in_name)
                .then(|| model::snippet(&t.description, &words, 90))
                .flatten();
            let hit = h.clone();
            div()
                .id(SharedString::from(format!("hit-{i}")))
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Option)
                        .selected(i == at)
                        .attr("data-hit", i.to_string()),
                ))
                .flex()
                .items_start()
                .gap(px(8.))
                .rounded(px(6.))
                .px(px(8.))
                .py(px(6.))
                // A row of one line is 30.75px in Chromium: whole pixels here, alternating so they stay in place.
                .when(more.is_none(), |d| {
                    d.h(px(super::card::stacked_row(i, 30.75, 0.)))
                })
                .cursor_pointer()
                .text_size(px(12.5))
                .line_height(px(18.75))
                .when(i == at, |d| d.bg(white(0.05)))
                .when(h.archived || t.status == Status::Done, |d| d.opacity(0.7))
                .on_mouse_move(cx.listener(move |b, _, _, cx| b.set_search_pick(i, cx)))
                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                    window.prevent_default()
                })
                .on_click(cx.listener(move |b, _, window, cx| b.open_hit(&hit, window, cx)))
                .child(
                    div()
                        .mt(px(2.))
                        .flex_none()
                        .child(status_icon(ws(t.status), 13)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.5))
                                        .child(mono(&h.key, theme::muted().into())),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(marked(
                                    if t.title.is_empty() {
                                        "Untitled"
                                    } else {
                                        &t.title
                                    },
                                    theme::fg().into(),
                                ))),
                        )
                        .when_some(more, |d, m| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .line_height(px(17.25))
                                    .child(marked(&m, theme::faint().into())),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .pt(px(1.))
                        .text_size(px(11.))
                        .line_height(px(16.5))
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!(
                            "{}{}",
                            match (&h.project, many) {
                                (Some(p), true) => format!("{p} · "),
                                _ => String::new(),
                            },
                            if h.archived { "Archived" } else { status }
                        ))),
                )
                .into_any_element()
        })
        .collect();
    let anchor_right = wide;
    let panel =
        div()
            .id("search-hits")
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .attr("class", "overflow-y-auto")
                    .scroll_handle(&b.hits_scroll),
            ))
            .track_scroll(&b.hits_scroll)
            .occlude()
            .mt(px(4.))
            .w(px(w))
            .max_h(window.viewport_size().height * 0.7)
            .overflow_y_scroll()
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .p(px(4.))
            .shadow(theme::shadow_2xl(0.5))
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .child(
                div().flex().flex_col().children(rows).a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::ListBox).name("Tasks found"),
                ),
            )
            .when(found == 0, |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(12.5))
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text("No tasks found")),
                )
            })
            .when(found > hits.len(), |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .pt(px(4.))
                        .pb(px(2.))
                        .text_size(px(11.5))
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!(
                            "{} more: type more to narrow the search",
                            found - hits.len()
                        ))),
                )
            })
            .child(huntaway_a11y::close_scroller());
    float(
        field,
        if anchor_right {
            gpui::Anchor::BottomRight
        } else {
            gpui::Anchor::BottomLeft
        },
        if anchor_right {
            gpui::Anchor::TopRight
        } else {
            gpui::Anchor::TopLeft
        },
        (0., 0.),
        12.,
        4,
        panel,
    )
}

enum Kind {
    Project,
    Other,
}

fn self_kind(b: &TaskBoard) -> Kind {
    match b.kind {
        model::BoardKind::Project { .. } => Kind::Project,
        _ => Kind::Other,
    }
}

/// A checkbox item of the filter menu.
fn check_item(
    id: SharedString,
    checked: bool,
    label: Vec<AnyElement>,
    on: impl Fn(&mut TaskBoard, &mut Context<TaskBoard>) + 'static,
    cx: &mut Context<TaskBoard>,
) -> AnyElement {
    div()
        .id(id)
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::MenuItemCheckbox).checked(checked),
        ))
        .flex()
        .w_full()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .px(px(8.))
        .py(px(4.))
        .cursor_pointer()
        .text_size(px(12.5))
        .line_height(px(18.75))
        .text_color(theme::fg())
        .hover(|s| s.bg(white(0.05)))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(14.))
                .rounded(px(3.))
                .border_1()
                .map(|d| {
                    if checked {
                        d.border_color(theme::accent())
                            .bg(alpha(theme::accent(), 0.8))
                            .child(icon("check", 11., theme::bg()))
                    } else {
                        d.border_color(theme::line_strong())
                    }
                }),
        )
        .children(label)
        .on_click(cx.listener(move |b, _, _, cx| on(b, cx)))
        .into_any_element()
}

fn heading(t: &'static str, first: bool) -> AnyElement {
    div()
        .px(px(8.))
        .pt(px(if first { 4. } else { 8. }))
        .pb(px(4.))
        .text_size(px(11.))
        .line_height(px(16.5))
        .text_color(theme::faint())
        .child(t.to_uppercase().a11y(huntaway_a11y::text_node(t)))
        .into_any_element()
}

/// The Filter button's menu (`FilterMenu`), which stays open while filters are picked.
fn filter_menu(
    b: &TaskBoard,
    tasks: &BoardTasks,
    button: gpui::Bounds<gpui::Pixels>,
    wide: bool,
    viewport: gpui::Size<gpui::Pixels>,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let q = b.query.clone();
    let mut items: Vec<AnyElement> = vec![heading("Status", true)];
    for &(s, label) in model::STATUSES.iter() {
        let on = q.statuses.contains(&s);
        items.push(check_item(
            format!("f-s-{}", s.as_str()).into(),
            on,
            vec![
                status_icon(ws(s), 13).into_any_element(),
                div().child(huntaway_a11y::text(label)).into_any_element(),
            ],
            move |b, cx| {
                let mut q = b.query.clone();
                q.statuses = model::toggled(&q.statuses, s);
                b.set_query(q, cx);
            },
            cx,
        ));
    }
    if tasks.kinds.len() > 1 {
        items.push(heading("Type", false));
        for &(k, label) in KINDS.iter().filter(|(k, _)| tasks.kinds.contains(k)) {
            items.push(check_item(
                format!("f-k-{label}").into(),
                q.kinds.contains(&k),
                vec![div().child(huntaway_a11y::text(label)).into_any_element()],
                move |b, cx| {
                    let mut q = b.query.clone();
                    q.kinds = model::toggled(&q.kinds, k);
                    b.set_query(q, cx);
                },
                cx,
            ));
        }
    }
    if tasks.project_options.len() > 1 {
        items.push(heading("Project", false));
        for (id, label) in tasks.project_options.clone() {
            let on = q.projects.contains(&id);
            items.push(check_item(
                format!("f-p-{id}").into(),
                on,
                vec![div().child(huntaway_a11y::text(label)).into_any_element()],
                move |b, cx| {
                    let mut q = b.query.clone();
                    q.projects = model::toggled(&q.projects, id.clone());
                    b.set_query(q, cx);
                },
                cx,
            ));
        }
    }
    items.push(heading("Only", false));
    for &(f, label) in FLAGS.iter() {
        items.push(check_item(
            format!("f-f-{label}").into(),
            q.flags.contains(&f),
            vec![div().child(huntaway_a11y::text(label)).into_any_element()],
            move |b, cx| {
                let mut q = b.query.clone();
                q.flags = model::toggled(&q.flags, f);
                b.set_query(q, cx);
            },
            cx,
        ));
    }
    if q.is_filtering() {
        items.push(
            div()
                .mx(px(4.))
                .my(px(4.))
                .h(px(1.))
                .bg(theme::line())
                .into_any_element(),
        );
        items.push(
            div()
                .id("clear-filters")
                .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                    huntaway_a11y::Role::Button,
                )))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .px(px(8.))
                .py(px(4.))
                .cursor_pointer()
                .text_size(px(12.5))
                .line_height(px(18.75))
                .text_color(theme::muted())
                .hover(|s| s.bg(white(0.05)).text_color(theme::fg()))
                .child(icon("x", 13., theme::muted()))
                .child(huntaway_a11y::text("Clear filters"))
                .on_click(cx.listener(|b, _, _, cx| b.set_query(BoardQuery::default(), cx)))
                .into_any_element(),
        );
    }
    let panel = div()
        .id("filter-menu")
        .track_scroll(&b.filter_scroll)
        .occlude()
        .mt(px(4.))
        .w(px(240.))
        // `max-h-[70vh]`.
        .max_h(viewport.height * 0.7)
        .overflow_y_scroll()
        .rounded(px(8.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .p(px(4.))
        .shadow(theme::shadow_2xl(0.5))
        .on_mouse_down_out(cx.listener(|b, _, window, cx| {
            let on_button = b
                .filter_button
                .get()
                .is_some_and(|r| r.contains(&window.mouse_position()));
            if !on_button {
                b.filter_open = false;
                cx.notify();
            }
        }))
        .children(items)
        .a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Menu)
                .attr("data-modal", "")
                .attr("class", "overflow-y-auto")
                .scroll_handle(&b.filter_scroll),
        );
    if wide {
        float(
            button,
            gpui::Anchor::BottomRight,
            gpui::Anchor::TopRight,
            (0., 0.),
            8.,
            4,
            panel,
        )
        .into_any_element()
    } else {
        // `left-0`: under the button, running off the window's right edge where it's narrower than that (a phone),
        // as the React menu does.
        gpui::deferred(
            gpui::anchored()
                .attach(button, gpui::Anchor::BottomLeft)
                .anchor(gpui::Anchor::TopLeft)
                .snap_to_window_with_margin(gpui::Edges {
                    top: px(8.),
                    bottom: px(8.),
                    left: px(8.),
                    // GPUI moves it back by its overflow and this margin: by nothing.
                    right: -(button.left() + px(240.) - viewport.width).max(px(0.)),
                })
                .child(panel),
        )
        .priority(4)
        .into_any_element()
    }
}

/// A filter in the filter bar, to take off (`chip`).
fn chip(
    id: SharedString,
    label: Vec<AnyElement>,
    remove: impl Fn(&mut TaskBoard, &mut Context<TaskBoard>) + 'static,
    cx: &mut Context<TaskBoard>,
) -> AnyElement {
    div()
        .child(huntaway_a11y::open(huntaway_a11y::Node::new(
            huntaway_a11y::Role::Text,
        )))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .pr(px(2.))
        .pl(px(8.))
        .text_size(px(12.))
        .text_color(theme::fg())
        .children(label)
        .child(
            div()
                .id(id)
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                        .title("Remove this filter"),
                ))
                .tooltip(huntaway_widgets::tooltip::text("Remove this filter"))
                .flex()
                .items_center()
                .justify_center()
                .size(px(20.))
                .rounded(px(4.))
                .cursor_pointer()
                .child(icon("x", 11., theme::faint()))
                .on_click(cx.listener(move |b, _, _, cx| remove(b, cx))),
        )
        .into_any_element()
}

/// Under the header while anything is filtered: how many tasks show and each filter; with `tools` (the board is too
/// narrow for them in its header) always, with the search, Filter and Sort first (`FilterBar`).
pub fn filter_bar(
    b: &TaskBoard,
    tasks: &BoardTasks,
    tools: bool,
    narrow: bool,
    window: &mut Window,
    cx: &mut Context<TaskBoard>,
) -> impl IntoElement {
    let q = b.query.clone();
    let named = |opts: &[(String, String)], id: &str| {
        opts.iter()
            .find(|(i, _)| i == id)
            .map_or(id.to_owned(), |(_, l)| l.clone())
    };
    let mut row: Vec<AnyElement> = vec![];
    if tools {
        row.extend(query_controls(b, narrow, window, cx));
    }
    if q.is_filtering() {
        row.push(
            div()
                .mr(px(4.))
                .when(tools, |d| d.ml(px(8.)))
                .child(self::label(
                    window,
                    format!(
                        "{} of {} task{}",
                        tasks.shown_count,
                        tasks.total,
                        if tasks.total == 1 { "" } else { "s" }
                    ),
                ))
                .into_any_element(),
        );
        for s in q.statuses.clone() {
            row.push(chip(
                format!("chip-s-{}", s.as_str()).into(),
                vec![
                    status_icon(ws(s), 12).into_any_element(),
                    self::label(window, model::status_label(s)).into_any_element(),
                ],
                move |b, cx| {
                    let mut q = b.query.clone();
                    q.statuses = model::toggled(&q.statuses, s);
                    b.set_query(q, cx)
                },
                cx,
            ));
        }
        for k in q.kinds.clone() {
            let label = KINDS.iter().find(|(x, _)| *x == k).map_or("", |x| x.1);
            row.push(chip(
                format!("chip-k-{label}").into(),
                vec![self::label(window, label).into_any_element()],
                move |b, cx| {
                    let mut q = b.query.clone();
                    q.kinds = model::toggled(&q.kinds, k);
                    b.set_query(q, cx)
                },
                cx,
            ));
        }
        for p in q.projects.clone() {
            let label = named(&tasks.project_options, &p);
            row.push(chip(
                format!("chip-p-{p}").into(),
                vec![self::label(window, label).into_any_element()],
                move |b, cx| {
                    let mut q = b.query.clone();
                    q.projects = model::toggled(&q.projects, p.clone());
                    b.set_query(q, cx)
                },
                cx,
            ));
        }
        for f in q.flags.clone() {
            let label = FLAGS.iter().find(|(x, _)| *x == f).map_or("", |x| x.1);
            row.push(chip(
                format!("chip-f-{label}").into(),
                vec![self::label(window, label).into_any_element()],
                move |b, cx| {
                    let mut q = b.query.clone();
                    q.flags = model::toggled(&q.flags, f);
                    b.set_query(q, cx)
                },
                cx,
            ));
        }
        row.push(
            div()
                .id("clear-all")
                .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                    huntaway_a11y::Role::Button,
                )))
                .ml(px(4.))
                .cursor_pointer()
                .text_color(theme::muted())
                .hover(|s| s.text_color(theme::fg()).underline())
                .child(self::label(window, "Clear all"))
                .on_click(cx.listener(|b, _, _, cx| b.set_query(BoardQuery::default(), cx)))
                .into_any_element(),
        );
    }
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .border_b_1()
        .border_color(theme::line())
        .bg(alpha(theme::panel(), 0.6))
        .px(px(if narrow { 12. } else { 20. }))
        .py(px(6.))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(theme::muted())
        .children(row)
}

/// The reminder presets from `now` (ms), each with the time it sets (ui/reminders.ts's `reminderPresets`). The
/// mornings are this page's 9:00.
pub fn reminder_presets(now: i64) -> [(&'static str, i64); 4] {
    use chrono::{Datelike, Local, TimeZone};
    let local = Local
        .timestamp_millis_opt(now)
        .single()
        .unwrap_or_else(Local::now);
    let morning = |days: i64| {
        let d = local.date_naive() + chrono::Duration::days(days);
        d.and_hms_opt(9, 0, 0)
            .and_then(|n| Local.from_local_datetime(&n).earliest())
            .map_or(now + days * 86_400_000, |t| t.timestamp_millis())
    };
    // To the next Monday: 1 to 7 days on.
    let weekday = i64::from(local.weekday().num_days_from_monday());
    let to_monday = 7 - weekday;
    [
        ("In 1 hour", now + 3_600_000),
        ("In 3 hours", now + 3 * 3_600_000),
        ("Tomorrow at 9:00", morning(1)),
        ("Next Monday at 9:00", morning(to_monday)),
    ]
}

impl TaskBoard {
    /// Whether `at` is on a bin's popover that shows.
    pub fn over_bin(&self, at: gpui::Point<gpui::Pixels>) -> bool {
        [
            (self.reminders_bin, &self.reminders_popover),
            (self.merge_bin, &self.merge_popover),
        ]
        .into_iter()
        .any(|(s, m)| s != BinShown::Closed && m.get().is_some_and(|r| r.contains(&at)))
    }

    /// A drag is over: a bin's popover that hovering or the drag opened closes (`Bin`'s drag end; a pinned one stays).
    pub fn end_bin_drag(&mut self) {
        for s in [&mut self.reminders_bin, &mut self.merge_bin] {
            if matches!(*s, BinShown::Hover | BinShown::Dragged) {
                *s = BinShown::Closed;
            }
        }
    }

    /// Escape closes a pinned bin's popover, and goes no further (`Bin`'s keydown, which prevents the panel's).
    pub fn bins_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        if e.keystroke.key != "escape" {
            return;
        }
        let mut closed = std::mem::take(&mut self.filter_open);
        for s in [&mut self.reminders_bin, &mut self.merge_bin] {
            if *s == BinShown::Pinned {
                *s = BinShown::Closed;
                closed = true;
            }
        }
        if closed {
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// A card menu's Remind me (task/Reminders.tsx's `reminderMenu`): the presets, At…, and Clear reminder when it has
    /// one.
    pub fn reminder_menu(
        &mut self,
        task: &model::HTask,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> huntaway_widgets::menu::MenuItem {
        let now = self.app.read(cx).now();
        let (view, pick_view, t) = (cx.entity(), cx.entity(), task.clone());
        crate::board::dialogs::reminder_menu(
            task,
            now,
            std::rc::Rc::new(move |patch, cx| {
                let t = t.clone();
                view.update(cx, |b, cx| b.save_marks(&t, patch, cx))
            }),
            std::rc::Rc::new(move |t, window, cx| {
                pick_view.update(cx, |b, cx| b.pick_reminder(t, window, cx))
            }),
        )
    }

    /// A task dropped on the Reminders bin: when to be reminded about it (`reminderItems`' presets).
    pub fn ask_reminder(
        &mut self,
        id: &str,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.app.read(cx).now();
        let Some(task) = self.app.read(cx).board.tasks.get(id).cloned() else {
            return;
        };
        let (view, pick_view, t) = (cx.entity(), cx.entity(), task.clone());
        let items = crate::board::dialogs::reminder_items(
            &task,
            now,
            std::rc::Rc::new(move |patch, cx| {
                let t = t.clone();
                view.update(cx, |b, cx| b.save_marks(&t, patch, cx))
            }),
            std::rc::Rc::new(move |t, window, cx| {
                pick_view.update(cx, |b, cx| b.pick_reminder(t, window, cx))
            }),
        );
        self.show_menu(at, Some("Remind me about it".into()), items, window, cx);
    }
}

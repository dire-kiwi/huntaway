//! The starred tasks, and those with a reminder (sidebar/MarkedTasks.tsx): soonest first, the due ones in amber. Each
//! section is only there while it has tasks; which are collapsed is saved in this browser.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::route::Route;
use huntaway_client::storage;
use huntaway_widgets::theme::{self, tw};

use super::{Here, Sidebar};
use crate::model;
use crate::parts::{Places, Weight, icon, nav_item_titled, star_filled};

impl Sidebar {
    /// The starred tasks and those with a reminder (`MarkedTasks`).
    pub(super) fn marked_tasks(
        &self,
        here: &Here,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let board = &app.board;
        let now = app.now();
        let ids: Vec<&str> = board.projects.iter().map(|p| p.id.as_str()).collect();
        let starred = model::starred_tasks(board.tasks.values(), &ids);
        let reminders = model::reminder_tasks(board.tasks.values());
        if starred.is_empty() && reminders.is_empty() && self.marked_err.is_none() {
            return None;
        }
        let collapsed: HashSet<String> = storage::collapsed_sections()
            .get(&app.store)
            .into_iter()
            .collect();
        let open_id = match &here.route {
            Route::Task { task_id } => Some(task_id.clone()),
            _ => here.panel_task.clone(),
        };
        let due = reminders.iter().filter(|t| model::is_due(t, now)).count();
        let app_entity = self.app.clone();
        let this = cx.entity();
        let row = |t: &model::HTask, right: AnyElement, title: String| {
            let id = t.id.clone();
            let app = app_entity.clone();
            let (this, menu_t) = (this.clone(), t.clone());
            let (pressed, pressed_t) = (this.clone(), t.clone());
            nav_item_titled(
                SharedString::from(format!("marked-{}", t.id)),
                div()
                    .font_family(theme::MONO)
                    .text_size(px(10.5))
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(t.key.clone())),
                t.title.clone(),
                open_id.as_deref() == Some(t.id.as_str()),
                false,
                narrow,
                Some(right),
                Some(title),
                None,
            )
            .on_click(move |_, _, cx| app.update(cx, |a, cx| a.open_task(&id, cx)))
            .on_mouse_down(gpui::MouseButton::Right, move |e, window, cx| {
                cx.stop_propagation();
                this.update(cx, |s, cx| s.marked_menu(&menu_t, e.position, window, cx))
            })
            .child(Places::long_press(move |at, window, cx| {
                pressed.update(cx, |s, cx| s.marked_menu(&pressed_t, at, window, cx))
            }))
            .into_any_element()
        };
        let mut sections: Vec<AnyElement> = vec![];
        let heading = |key: &'static str,
                       label: &'static str,
                       open: bool,
                       right: Option<AnyElement>,
                       cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("section-{key}")))
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button).expanded(open),
                ))
                .flex()
                .h(px(28.))
                .w_full()
                .items_center()
                .gap(px(4.))
                .px(px(8.))
                .cursor_pointer()
                .text_size(px(11.))
                .semibold()
                .text_color(theme::faint())
                .hover(|s| s.text_color(theme::muted()))
                .child(icon(
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                    theme::faint(),
                ))
                .child(
                    div().flex_1().child(
                        label
                            .to_uppercase()
                            .a11y(huntaway_a11y::text_node(label.to_string())),
                    ),
                )
                .children(right)
                .on_click(cx.listener(move |s, _, _, cx| s.toggle_section(key, cx)))
                .into_any_element()
        };
        if !starred.is_empty() {
            let open = !collapsed.contains("starred");
            let rows: Vec<AnyElement> = if open {
                starred
                    .iter()
                    .map(|t| {
                        let star = star_filled(11., tw::amber_300()).into_any_element();
                        row(t, star, t.title.clone())
                    })
                    .collect()
            } else {
                vec![]
            };
            sections.push(
                div()
                    .flex()
                    .flex_col()
                    .child(heading("starred", "Starred", open, None, cx))
                    .child(
                        div().flex().flex_col().gap(px(2.)).children(rows).a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Starred"),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if !reminders.is_empty() {
            let open = !collapsed.contains("reminders");
            let badge = crate::parts::due_badge(due).map(IntoElement::into_any_element);
            let head = heading("reminders", "Reminders", open, badge, cx);
            let mut rows: Vec<AnyElement> = vec![];
            if open {
                for t in &reminders {
                    let on = model::is_due(t, now);
                    let color = if on { tw::amber_300() } else { theme::faint() };
                    let at = t
                        .remind_at
                        .as_deref()
                        .map(crate::automations::text::locale_string);
                    let mut title = format!("{}\nReminder: {}", t.title, at.unwrap_or_default());
                    if let Some(note) = &t.reminder {
                        title += &format!("\n{note}");
                    }
                    rows.push(row(
                        t,
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(11.))
                            .text_color(color)
                            .child(icon(if on { "bell-ring" } else { "bell" }, 11., color))
                            .child(huntaway_a11y::text(
                                t.remind_at
                                    .as_deref()
                                    .map(|at| model::reminder_label(at, now))
                                    .unwrap_or_default(),
                            ))
                            .into_any_element(),
                        title,
                    ));
                }
            }
            sections.push(
                div()
                    .flex()
                    .flex_col()
                    .child(head)
                    .child(div().flex().flex_col().gap(px(2.)).children(rows).a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Group).name("Reminders"),
                    ))
                    .into_any_element(),
            );
        }
        if let Some(err) = self.marked_err.clone() {
            sections.push(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(px(11.5))
                    .text_color(tw::red_400())
                    .child(div().flex_1().min_w_0().child(huntaway_a11y::text(err)))
                    .child(
                        huntaway_widgets::controls::IconButton::new(
                            "marked-error",
                            huntaway_widgets::Icon::X,
                            12.,
                        )
                        .title("Dismiss")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.marked_err = None;
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .pb(px(8.))
                .children(sections)
                .into_any_element(),
        )
    }
}

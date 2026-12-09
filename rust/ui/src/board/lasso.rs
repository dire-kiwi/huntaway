//! The lasso (board/Lasso.tsx): Ctrl + right-drag on the board draws a path that picks the tasks it goes round or over
//! (with Shift, adding to those picked); Ctrl + right-click picks or lets go of the task under it. The path is drawn
//! over the window, and while tasks are picked a bar over the board's foot says how many, to let them go.

use gpui::{
    AnyElement, Entity, IntoElement, ParentElement, PathBuilder, Styled, canvas, div, prelude::*,
    px,
};
use huntaway_widgets::theme::{self, alpha};

use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::Button;

use super::TaskBoard;
use crate::app::AppState;
use crate::parts::icon;

/// The lasso being drawn, over the whole window (`LassoPath`): filled faintly, its edge dashed.
pub fn lasso_path(b: &TaskBoard) -> Option<AnyElement> {
    let points = b.lasso.as_ref()?.points.clone();
    if points.len() < 2 {
        return None;
    }
    Some(
        gpui::deferred(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let mut fill = PathBuilder::fill();
                    let mut edge = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
                    for (i, p) in points.iter().enumerate() {
                        if i == 0 {
                            fill.move_to(*p);
                            edge.move_to(*p);
                        } else {
                            fill.line_to(*p);
                            edge.line_to(*p);
                        }
                    }
                    fill.close();
                    edge.close();
                    if let Ok(path) = fill.build() {
                        window.paint_path(path, alpha(theme::accent(), 0.08));
                    }
                    if let Ok(path) = edge.build() {
                        window.paint_path(path, theme::accent());
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .a11y(Node::new(Role::Generic).attr("data-lasso", "")),
        )
        .priority(6)
        .into_any_element(),
    )
}

/// Over the board's foot while tasks are picked (`SelectionBar`): how many, the Pen button that puts them in a pen
/// (where they can be), and the button that lets them go.
pub fn selection_bar(
    count: usize,
    narrow: bool,
    app: Entity<AppState>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    if count == 0 {
        return None;
    }
    let pen = app.read(cx).extras.clone().filter(|e| {
        let picked: Vec<String> = app.read(cx).picked.iter().cloned().collect();
        picked.iter().any(|id| {
            e.read(cx)
                .board
                .tasks
                .get(id)
                .is_some_and(|t| !crate::pens::pen_items(e, t, &picked, "", cx).is_empty())
        })
    });
    Some(
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(if narrow { 16. } else { 24. }))
            .flex()
            .justify_center()
            .child(
                div()
                    // Not the cards behind it.
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme::line_strong())
                    .bg(theme::panel())
                    .px(px(12.))
                    .py(px(8.))
                    .text_size(px(12.5))
                    .shadow(theme::shadow_2xl(0.5))
                    .child(
                        div()
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(format!(
                                "{count} task{} picked",
                                if count == 1 { "" } else { "s" }
                            ))),
                    )
                    .when_some(pen, |d, e| {
                        d.child(
                            Button::new("pen-picked")
                                .primary()
                                .small()
                                .icon(Icon::Fence, 13.)
                                .label("Pen")
                                .title("Put the picked tasks in a pen, or take them out")
                                .on_click(move |ev, window, cx| {
                                    let at = ev.position();
                                    crate::pens::open_picked_pen_menu(&e, at, window, cx)
                                }),
                        )
                    })
                    .child(
                        div()
                            .id("clear-picked")
                            .child(huntaway_a11y::open(
                                Node::new(Role::Button).title("Let go of the picked tasks (Esc)"),
                            ))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::white(0.05)))
                            .tooltip(huntaway_widgets::tooltip::text(
                                "Let go of the picked tasks (Esc)",
                            ))
                            .child(icon("x", 14., theme::muted()))
                            .on_click(move |_, _, cx| {
                                app.update(cx, |a, cx| a.set_picked([], cx));
                            }),
                    )
                    .a11y(
                        Node::new(Role::Toolbar)
                            .name("Picked tasks")
                            .attr("data-selection-bar", ""),
                    ),
            )
            .into_any_element(),
    )
}

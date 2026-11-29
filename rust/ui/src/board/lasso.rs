//! The lasso (board/Lasso.tsx): Ctrl + right-drag on the board draws a path that picks the tasks it goes round or over
//! (with Shift, adding to those picked); Ctrl + right-click picks or lets go of the task under it. The path is drawn
//! over the window, and while tasks are picked a bar over the board's foot says how many, to let them go.

use gpui::{
    AnyElement, Entity, IntoElement, ParentElement, PathBuilder, Styled, canvas, div, prelude::*,
    px,
};
use huntaway_widgets::theme::{self, alpha};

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
            .size_full(),
        )
        .priority(6)
        .into_any_element(),
    )
}

/// Over the board's foot while tasks are picked (`SelectionBar`). HOOK(G2.3): its Pen button.
pub fn selection_bar(count: usize, narrow: bool, app: Entity<AppState>) -> Option<AnyElement> {
    if count == 0 {
        return None;
    }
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
                    .child(
                        div()
                            .id("clear-picked")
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
                    ),
            )
            .into_any_element(),
    )
}

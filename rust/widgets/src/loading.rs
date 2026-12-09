//! Loading.tsx and NotYet.tsx: the spinner a query shows while it's first read, the error box when it failed, and what
//! a page of a later milestone shows until it comes over.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Div, Hsla, IntoElement, SharedString, Transformation, div,
    percentage, prelude::*, px,
};

use crate::text::{TextStyles, line_box};
use crate::{Icon, icon, theme};

/// Lucide's `Loader2` turning once a second (`animate-spin`); still where motion is reduced.
pub fn spinner(size: f32, color: impl Into<Hsla>) -> AnyElement {
    let svg = icon(Icon::Loader2, size, color);
    if crate::reduced_motion() {
        return svg.into_any_element();
    }
    svg.with_animation(
        "spin",
        Animation::new(Duration::from_secs(1)).repeat(),
        |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
    )
    .into_any_element()
}

/// What a query's result shows (`Loading`): the spinner until the first answer, the error box when it failed, else
/// what it read.
pub enum Loaded<T> {
    Waiting,
    Failed(String),
    Done(T),
}

impl<T> Loaded<T> {
    /// `children` with what it read; the spinner or the error box otherwise.
    pub fn render(self, children: impl FnOnce(T) -> AnyElement) -> AnyElement {
        match self {
            Loaded::Waiting => spinner(13., theme::fg()),
            Loaded::Failed(e) => crate::modal::error_box(e).into_any_element(),
            Loaded::Done(v) => children(v),
        }
    }
}

/// What a page or panel of a later milestone shows on this server until its components come over (`NotYet`).
pub fn not_yet(what: impl Into<SharedString>) -> Div {
    div()
        .p(px(32.))
        .text_px(13.)
        .text_color(theme::muted())
        .child(
            div()
                .mb(px(4.))
                .h(line_box(14., 1.5))
                .text_px(14.)
                .semibold()
                .text_color(theme::fg())
                .child(what.into()),
        )
        // One line: as tall as Chromium draws it (text::line_box).
        .child(
            div()
                .h(line_box(13., 1.5))
                .child(crate::a11y::text("Not yet on this server.")),
        )
}

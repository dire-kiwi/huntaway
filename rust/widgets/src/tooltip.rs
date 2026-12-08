//! What the web UI shows through `title` attributes: the browser's tooltip, a line of text in a small box after the
//! pointer rests on the element. GPUI's `.tooltip(…)` takes a view; [`text`] makes one.

use gpui::{AnyView, App, Context, IntoElement, Render, SharedString, Window, div, prelude::*, px};

use huntaway_a11y::{A11yExt as _, Node, Semantic};

use crate::text::TextStyles;
use crate::theme;

pub struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Chromium's tooltip in a dark page: a grey box with a light border, 12px text.
        div().pl(px(8.)).pt(px(10.)).child(
            div()
                .max_w(px(400.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme::line_strong())
                .bg(theme::panel_2())
                .px(px(6.))
                .py(px(3.))
                .font_family(theme::SANS)
                .text_px(12.)
                .leading(1.35)
                .text_color(theme::fg())
                .shadow(theme::shadow_xl(0.3))
                .child(self.0.clone()),
        )
    }
}

/// A tooltip builder for `.tooltip(…)` showing `text`.
pub fn text(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}

/// An element with a `title`: shown as the pointer rests on it, and its element's in the accessibility mirror. Call it
/// last, as [`huntaway_a11y::A11yExt::a11y`].
pub trait Titled: StatefulInteractiveElement + IntoElement + Sized {
    fn titled(self, node: Node, title: impl Into<SharedString>) -> Semantic {
        let title = title.into();
        self.tooltip(text(title.clone())).a11y(node.title(title))
    }
}

impl<E: StatefulInteractiveElement + IntoElement> Titled for E {}

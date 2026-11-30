//! A scrolling area with the scrollbar the web UI's pages have (`scrollbar-width: thin; scrollbar-color: #2c2c38
//! transparent` in index.css): GPUI scrolls without drawing one. Chromium's thin scrollbar takes its width beside the
//! content and draws its thumb in the colour, with no track and no arrows; this draws the same, and follows the wheel.

use gpui::{
    AnyElement, App, Div, ElementId, IntoElement, ParentElement, Pixels, RenderOnce, ScrollHandle,
    StyleRefinement, Styled, Window, canvas, div, prelude::*, px,
};
use smallvec::SmallVec;

use crate::theme;

/// The width Chromium gives a thin scrollbar.
pub const SCROLLBAR_WIDTH: f32 = 11.;

/// A thumb for content `content` tall in a viewport `viewport` tall scrolled `offset` down (negative, as GPUI's), in a
/// gutter of the viewport's height: its top and height, or `None` when it all fits.
pub fn thumb(viewport: f32, content: f32, offset: f32) -> Option<(f32, f32)> {
    if content <= viewport + 0.5 || viewport <= 0. {
        return None;
    }
    let height = (viewport * viewport / content).max(18.).min(viewport);
    let travel = viewport - height;
    let scrolled = (-offset).clamp(0., content - viewport);
    Some((travel * scrolled / (content - viewport), height))
}

/// The scrollbar for `handle`'s area: the gutter, and the thumb where the content scrolls.
pub fn scrollbar(handle: &ScrollHandle) -> Div {
    let bounds = handle.bounds();
    let viewport = f32::from(bounds.size.height);
    let max = f32::from(handle.max_offset().y);
    let offset = f32::from(handle.offset().y);
    div()
        .relative()
        .flex_none()
        .w(px(SCROLLBAR_WIDTH))
        .h_full()
        .when_some(
            thumb(viewport, viewport + max, offset),
            |d, (top, height)| {
                d.child(
                    div()
                        .absolute()
                        .top(px(top + 2.))
                        .left(px(2.))
                        .w(px(SCROLLBAR_WIDTH - 4.))
                        .h(px((height - 4.).max(8.)))
                        .rounded_full()
                        .bg(theme::scrollbar()),
                )
            },
        )
}

/// An area that scrolls up and down, with the page's scrollbar beside its content when it doesn't all fit. Style it
/// as its box (its size, padding goes on what's in it).
#[derive(IntoElement)]
pub struct ScrollArea {
    id: ElementId,
    handle: Option<ScrollHandle>,
    style: StyleRefinement,
    children: SmallVec<[AnyElement; 2]>,
}

impl ScrollArea {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            handle: None,
            style: StyleRefinement::default(),
            children: SmallVec::new(),
        }
    }

    /// Scrolls with `handle` (to scroll it from outside, or read where it is).
    pub fn track(mut self, handle: &ScrollHandle) -> Self {
        self.handle = Some(handle.clone());
        self
    }
}

impl Styled for ScrollArea {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for ScrollArea {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

impl RenderOnce for ScrollArea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = match self.handle {
            Some(h) => h,
            None => window
                .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new())
                .read(cx)
                .clone(),
        };
        let fits = |h: &ScrollHandle| {
            thumb(
                f32::from(h.bounds().size.height),
                f32::from(h.bounds().size.height + h.max_offset().y),
                0.,
            )
            .is_none()
        };
        let drawn = fits(&handle);
        let check = handle.clone();
        // Once laid out: if the content's fit changed, draw again with (or without) the scrollbar.
        let watch = canvas(
            move |_, window, cx| {
                if fits(&check) != drawn {
                    window.defer(cx, |window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0();
        let mut outer = div().relative().flex().flex_row().overflow_hidden();
        outer.style().refine(&self.style);
        outer
            .child(
                div()
                    .id(self.id)
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .children(self.children),
            )
            .when(!drawn, |d| d.child(scrollbar(&handle)))
            .child(watch)
    }
}

/// How far `handle`'s area is scrolled down, in px.
pub fn scrolled(handle: &ScrollHandle) -> Pixels {
    -handle.offset().y
}

#[cfg(test)]
mod tests {
    use super::thumb;

    #[test]
    fn thumbs() {
        assert_eq!(thumb(100., 100., 0.), None);
        assert_eq!(thumb(100., 200., 0.), Some((0., 50.)));
        assert_eq!(thumb(100., 200., -100.), Some((50., 50.)));
        // No shorter than 18px.
        assert_eq!(thumb(100., 10_000., 0.), Some((0., 18.)));
    }
}

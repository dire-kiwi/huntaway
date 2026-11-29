//! A virtual list of rows of one height (diff lines, file trees, long lists): only the rows in view are drawn
//! (GPUI's `uniform_list`), with the page's scrollbar beside them ([`crate::scroll`]).

use std::ops::Range;

use gpui::{
    AnyElement, App, Div, ElementId, UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};

use crate::scroll::scrollbar;

/// `count` rows, `render` drawing those in `range`, scrolled by `handle`.
pub fn virtual_list(
    id: impl Into<ElementId>,
    count: usize,
    handle: &UniformListScrollHandle,
    render: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> Div {
    let base = handle.0.borrow().base_handle.clone();
    div()
        .flex()
        .flex_row()
        .overflow_hidden()
        .child(
            uniform_list(id, count, render)
                .track_scroll(handle)
                .flex_1()
                .h_full(),
        )
        .child(scrollbar(&base))
}

//! A field's marks in the page's accessibility mirror (see [`marks_a11y`]).

use gpui::{Entity, IntoElement, Styled as _};
use huntaway_a11y::{Node, Role};

use crate::input::TextInput;

/// The marks of `input` for the page's accessibility mirror, as the React dialog has them: an `aria-hidden` box of
/// spans with the marked text and its classes (`[aria-hidden] span[class*=bg-]`), at the marks' boxes. Put it after
/// the field, outside its node (it lays out as nothing).
pub fn marks_a11y(input: &Entity<TextInput>) -> impl IntoElement {
    let input = input.clone();
    gpui::canvas(
        move |_, window, cx| {
            if !huntaway_a11y::enabled() {
                return;
            }
            let i = input.read(cx);
            let text = i.text();
            for m in i.marks() {
                let Some(shown) = text.get(m.range.clone()) else {
                    continue;
                };
                let rects = i.range_bounds(m.range.clone());
                let Some(first) = rects.first().copied() else {
                    continue;
                };
                let bounds = rects.iter().skip(1).fold(first, |a, r| a.union(r));
                let mut node = Node::new(Role::Text)
                    .text(shown.to_owned())
                    .attr("class", m.class.clone());
                if let Some((name, value)) = &m.attr {
                    node = node.attr(*name, value.clone());
                }
                huntaway_a11y::leaf(
                    node.in_group(
                        Node::new(Role::Generic)
                            .key("marks")
                            .attr("aria-hidden", "true"),
                    ),
                    bounds,
                    window,
                );
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

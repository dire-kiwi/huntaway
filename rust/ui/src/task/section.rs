//! The parts the task's details are made of (details/Section.tsx): a section with its title and what goes right of it,
//! a labelled row, and the red box a failed change shows.

use gpui::{
    AnyElement, Div, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, prelude::*,
    px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use huntaway_widgets::{Icon, icon};

/// `<Section>`: `border-b border-line px-4 py-4`, its title (`text-[11px] font-semibold tracking-wide text-faint
/// uppercase`) and `right` on a line over its content, which a collapsed section leaves out.
pub fn section(title: &str, right: Option<AnyElement>, children: Option<AnyElement>) -> Div {
    let open = children.is_some();
    div()
        // `<section>`, its title's line its first child.
        .child(huntaway_a11y::open(Node::new(Role::Region)))
        .flex_none()
        .border_b_1()
        .border_color(theme::line())
        .px(px(16.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                // The title's line: 16.5px, the h3's, or 17.25 beside an Edit button; GPUI lays out whole pixels, and 17
                // puts what's under it on the pixel Chromium snaps it to either way.
                .h(px(17.))
                .when(open, |d| d.mb(px(10.)))
                .child(heading(title))
                .children(right)
                .a11y(Node::new(Role::Generic)),
        )
        .children(children)
}

/// [`section`] with its own title element (a collapsible one's button).
pub fn section_with(
    title: AnyElement,
    right: Option<AnyElement>,
    children: Option<AnyElement>,
) -> Div {
    let open = children.is_some();
    div()
        .child(huntaway_a11y::open(Node::new(Role::Region)))
        .flex_none()
        .border_b_1()
        .border_color(theme::line())
        .px(px(16.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(17.))
                .when(open, |d| d.mb(px(10.)))
                .child(title)
                .children(right)
                .a11y(Node::new(Role::Generic)),
        )
        .children(children)
}

/// A section that isn't [`section`]'s (one a caller lays out itself), as the mirror's `<section>`: `head` is its
/// title's line.
pub fn section_node(body: Div, head: Div) -> Div {
    body.child(huntaway_a11y::open(Node::new(Role::Region)))
        .child(head.a11y(Node::new(Role::Generic)))
}

/// A collapsible section's title: a chevron, turned when it's open, that shows or hides it.
pub fn collapsible_heading(title: &str, open: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .ml(px(-4.))
        // `rotate-90`: the chevron pointing down.
        .child(icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            12.,
            theme::faint(),
        ))
        .child(caps(title))
        // A `<button aria-expanded>` of the title (CSS upper-cases it).
        .child(huntaway_a11y::open(
            Node::new(Role::Button)
                .text(SharedString::from(title.to_owned()))
                .expanded(open),
        ))
}

/// The section title's text: 11px semibold capitals, faint: an `<h3>` of the title (CSS upper-cases it).
pub fn heading(title: &str) -> Div {
    caps(title).child(huntaway_a11y::open(
        Node::new(Role::Heading(3)).text(SharedString::from(title.to_owned())),
    ))
}

fn caps(title: &str) -> Div {
    div()
        .text_px(11.)
        .line_height(px(16.5))
        .font_weight(FontWeight::BOLD)
        .text_color(theme::faint())
        .whitespace_nowrap()
        .child(SharedString::from(title.to_uppercase()))
}

/// The small faint button right of a section's title ("Edit"), named `name` (`aria-label`: "Edit title").
pub fn title_button(label: &'static str) -> Div {
    named_title_button(label, None)
}

/// [`title_button`] with an accessible name of its own.
pub fn named_title_button(label: &'static str, name: Option<&'static str>) -> Div {
    let mut node = Node::new(Role::Button).text(label);
    if let Some(name) = name {
        node = node.name(name);
    }
    div()
        .child(huntaway_a11y::open(node))
        .text_px(11.5)
        .line_height(px(17.25))
        .text_color(theme::faint())
        .hover(|s| s.text_color(theme::fg()))
        .cursor_pointer()
        .child(label)
}

/// `<Row>`: a label 80px wide, faint, and its value, muted, at 12.5px.
pub fn row(label: &str, value: impl IntoElement) -> Div {
    div()
        .child(huntaway_a11y::open(huntaway_a11y::Node::new(
            huntaway_a11y::Role::Generic,
        )))
        .flex()
        .items_start()
        .gap(px(12.))
        .py(px(4.))
        .text_px(12.5)
        .line_height(px(18.75))
        .child(
            div()
                .w(px(80.))
                .flex_none()
                .text_color(theme::faint())
                .child(huntaway_a11y::text(SharedString::from(label.to_owned()))),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_color(theme::muted())
                .child(value),
        )
}

/// `rounded bg-red-500/10 p-2 text-[11.5px] whitespace-pre-wrap text-red-300`.
pub fn error(text: impl Into<SharedString>) -> Div {
    div()
        .rounded(px(4.))
        .bg(alpha(tw::red_500(), 0.1))
        .p(px(8.))
        .text_px(11.5)
        .line_height(px(17.25))
        .text_color(tw::red_300())
        .child(huntaway_a11y::text(text))
}

/// A muted paragraph of a section (`text-[12.5px] text-muted`).
pub fn note(text: impl Into<SharedString>) -> Div {
    div()
        .text_px(12.5)
        .line_height(px(18.75))
        .text_color(theme::muted())
        .child(huntaway_a11y::text(text))
}

/// A faint one (`text-[12.5px] text-faint`).
pub fn faint(text: impl Into<SharedString>) -> Div {
    note(text).text_color(theme::faint())
}

/// An area that scrolls up and down (`overflow-y-auto`) whose scrollbar takes no room: its thumb shows over the
/// content's right edge while the pointer is over it. (The React page's thin bar is hidden in the headless Chromium
/// the screens are compared in, so it takes no room there either.)
pub fn scroll_column(
    id: &'static str,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
    content: impl IntoElement,
) -> gpui::Stateful<Div> {
    let handle = window
        .use_keyed_state(
            gpui::ElementId::Name(format!("{id}-scroll").into()),
            cx,
            |_, _| gpui::ScrollHandle::new(),
        )
        .read(cx)
        .clone();
    scroll_column_by(id, &handle, content)
}

/// [`scroll_column`] with its owner's handle, for one who scrolls it.
pub fn scroll_column_by(
    id: &'static str,
    handle: &gpui::ScrollHandle,
    content: impl IntoElement,
) -> gpui::Stateful<Div> {
    let bounds = handle.bounds();
    let viewport = f32::from(bounds.size.height);
    let max = f32::from(handle.max_offset().y);
    let thumb =
        huntaway_widgets::scroll::thumb(viewport, viewport + max, f32::from(handle.offset().y));
    let group = SharedString::from(format!("{id}-scroll-group"));
    div()
        .id(id)
        .group(group.clone())
        .relative()
        .overflow_hidden()
        .child(
            div()
                .id(gpui::ElementId::Name(format!("{id}-scroller").into()))
                // The mirror's scroller: what's scrolled out keeps its box, and a click scrolls it in.
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                        .attr("class", "overflow-y-auto")
                        .scroll_handle(handle),
                ))
                .size_full()
                .overflow_y_scroll()
                .track_scroll(handle)
                // As wide as the column, whatever the content's own width (a paragraph's on one line).
                .child(div().w_full().min_w_0().child(content))
                .child(huntaway_a11y::close_scroller()),
        )
        .when_some(thumb, |d, (top, height)| {
            d.child(
                div()
                    .absolute()
                    .right(px(2.))
                    .top(px(top + 2.))
                    .w(px(7.))
                    .h(px((height - 4.).max(8.)))
                    .rounded_full()
                    .bg(theme::scrollbar())
                    .invisible()
                    .group_hover(group, |s| s.visible()),
            )
        })
}

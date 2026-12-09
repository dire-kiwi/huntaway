//! Small pieces the board's views share: text at the web UI's sizes, icons by name, the sidebar's rows and badges,
//! a profile's avatar, and where elements were drawn (for drops and the lasso).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Div, FontWeight, HitboxBehavior, Hsla, IntoElement, ParentElement, Pixels,
    SharedString, Styled, Svg, canvas, div, prelude::*, px, svg,
};
use huntaway_a11y::A11yExt as _;
use huntaway_widgets::theme::{self, alpha, white};

/// The sans at `size` on a line of `line_height` px.
pub fn text(size: f32, line_height: f32) -> Div {
    div().text_size(px(size)).line_height(px(line_height))
}

pub trait Weight: Styled + Sized {
    /// CSS's 600 (`font-semibold`), which a family of Regular and Bold draws in Bold.
    fn semibold(self) -> Self {
        self.font_weight(FontWeight::BOLD)
    }
}
impl<T: Styled> Weight for T {}

/// An icon of the asset source by its file name (lucide's kebab-case name, or one of the marks).
pub fn icon(name: &str, size: f32, color: impl Into<Hsla>) -> Svg {
    huntaway_widgets::asset_icon(format!("icons/{name}.svg"), size, color)
}

/// A filled star (lucide's `Star` with `fill="currentColor"`).
pub fn star_filled(size: f32, color: impl Into<Hsla>) -> Svg {
    huntaway_widgets::asset_icon("filled/star.svg", size, color)
}

/// A row of the sidebar (sidebar/NavItem.tsx): `active` is the open page's, `current` marks the profile the sidebar
/// lists with a bar at its left.
pub fn nav_item(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl NavLabel,
    active: bool,
    current: bool,
    narrow: bool,
    right: Option<AnyElement>,
) -> gpui::Stateful<Div> {
    nav_item_titled(id, icon, label, active, current, narrow, right, None, None)
}

/// [`nav_item`] with its `title` (its tooltip, and the mirror's) and, for a row that shows or leaves out the rows under
/// it, whether it's `expanded`.
#[allow(clippy::too_many_arguments)]
pub fn nav_item_titled(
    id: impl Into<SharedString>,
    icon: impl IntoElement,
    label: impl NavLabel,
    active: bool,
    current: bool,
    narrow: bool,
    right: Option<AnyElement>,
    title: Option<String>,
    expanded: Option<bool>,
) -> gpui::Stateful<Div> {
    let mut node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button).pressed(active);
    if current {
        node = node.attr("aria-current", "true");
    }
    if let Some(t) = &title {
        node = node.title(t.clone());
    }
    if let Some(e) = expanded {
        node = node.expanded(e);
    }
    div()
        .id(gpui::ElementId::Name(id.into()))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(if narrow { 40. } else { 32. }))
        .w_full()
        .gap(px(10.))
        .px(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(13.))
        .line_height(px(19.5))
        .text_color(if active || current {
            theme::fg()
        } else {
            theme::muted()
        })
        .when(active, |d| d.bg(theme::raised()))
        .when(!active, |d| {
            d.hover(move |s| {
                let s = s.bg(white(0.04));
                if current {
                    s
                } else {
                    s.text_color(theme::fg())
                }
            })
        })
        .when(current, |d| {
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.))
                    .bottom(px(6.))
                    .w(px(2.))
                    .rounded_full()
                    .bg(theme::accent()),
            )
        })
        .child(huntaway_a11y::open(node))
        .when_some(title, |d, t| d.tooltip(huntaway_widgets::tooltip::text(t)))
        .child(div().flex_none().flex().child(icon))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(label.into_label()),
        )
        .children(right)
        .child(huntaway_a11y::close())
}

/// A sidebar row's label: text (a text node too), or an element of the caller's.
pub trait NavLabel {
    fn into_label(self) -> AnyElement;
}

impl NavLabel for &'static str {
    fn into_label(self) -> AnyElement {
        huntaway_a11y::text(self).into_any_element()
    }
}

impl NavLabel for String {
    fn into_label(self) -> AnyElement {
        huntaway_a11y::text(self).into_any_element()
    }
}

impl NavLabel for SharedString {
    fn into_label(self) -> AnyElement {
        huntaway_a11y::text(self).into_any_element()
    }
}

impl NavLabel for Div {
    fn into_label(self) -> AnyElement {
        self.into_any_element()
    }
}

/// A count in a pill (NavItem.tsx's `Badge`): nothing for none.
pub fn badge(n: usize, bg: Hsla, color: impl Into<Hsla>) -> Option<Div> {
    badge_titled(n, bg, color, None)
}

/// [`badge`] with its `title`.
pub fn badge_titled(
    n: usize,
    bg: Hsla,
    color: impl Into<Hsla>,
    title: Option<String>,
) -> Option<Div> {
    (n > 0).then(|| {
        div()
            .flex_none()
            .min_w(px(18.))
            .h(px(18.))
            .px(px(6.))
            .rounded_full()
            .bg(bg)
            .text_color(color)
            .text_size(px(10.5))
            .line_height(px(18.))
            .semibold()
            .flex()
            .justify_center()
            .child({
                let node = huntaway_a11y::text_node(n.to_string());
                let node = match title {
                    Some(t) => node.title(t),
                    None => node,
                };
                n.to_string().a11y(node)
            })
    })
}

pub fn attention_badge(n: usize) -> Option<Div> {
    amber_badge(
        n,
        format!("{n} need{} attention", if n == 1 { "s" } else { "" }),
    )
}

/// How many reminders are due.
pub fn due_badge(n: usize) -> Option<Div> {
    amber_badge(
        n,
        format!("{n} reminder{} due", if n == 1 { "" } else { "s" }),
    )
}

fn amber_badge(n: usize, title: String) -> Option<Div> {
    badge_titled(
        n,
        alpha(theme::status(huntaway_widgets::Status::NeedsAttention), 0.2),
        theme::tw::amber_300(),
        Some(title),
    )
}

pub fn review_badge(n: usize) -> Option<Div> {
    badge_titled(
        n,
        alpha(theme::status(huntaway_widgets::Status::InReview), 0.2),
        theme::tw::violet_300(),
        Some(format!("{n} in review and ready to check")),
    )
}

/// What a project or group has waiting (`Counts`): ready to check in purple, needing attention in amber.
pub fn counts(attention: usize, ready: usize) -> Vec<AnyElement> {
    [review_badge(ready), attention_badge(attention)]
        .into_iter()
        .flatten()
        .map(IntoElement::into_any_element)
        .collect()
}

/// A profile's initial in a rounded square (Board.tsx's `ProfileAvatar`); `muted` greys it.
pub fn profile_avatar(name: &str, muted: bool, size: f32, text_size: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(4.))
        .bg(if muted {
            white(0.06)
        } else {
            alpha(theme::accent(), 0.2)
        })
        .text_color(if muted {
            theme::muted()
        } else {
            theme::accent()
        })
        .text_size(px(text_size))
        .line_height(px(text_size * 1.5))
        .font_weight(FontWeight::BOLD)
        .child({
            // Upper-cased as React's CSS does it: its text is the name's first letter as it is.
            let first = name.chars().next().unwrap_or('?');
            huntaway_a11y::A11yExt::a11y(
                first.to_uppercase().to_string(),
                huntaway_a11y::text_node(first.to_string()),
            )
        })
}

/// A strip's name written down it, as `writing-mode: vertical-rl` (12.5px on 18.75): an SVG of the turned word
/// (vertical.rs), in `color`.
pub fn vertical_text(word: &str, color: impl Into<Hsla>) -> Svg {
    let (w, h) = crate::vertical::size(word, 12.5, 18.75);
    svg()
        .path(SharedString::from(crate::vertical::path(word, 12.5, 18.75)))
        .w(px(w))
        .h(px(h))
        .flex_none()
        .text_color(color)
}

/// Where elements were last drawn, by a key, clipped to what showed of them: put [`Places::measure`] in each (a
/// `relative` parent). Drops find the card under the pointer, and the lasso the cards it takes in, from these.
#[derive(Clone, Default)]
pub struct Places(Rc<RefCell<HashMap<String, Bounds<Pixels>>>>);

impl Places {
    pub fn measure(&self, key: String) -> impl IntoElement {
        let map = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let shown = bounds.intersect(&window.content_mask().bounds);
                let mut m = map.borrow_mut();
                if shown.size.width > px(0.) && shown.size.height > px(0.) {
                    m.insert(key, shown);
                } else {
                    m.remove(&key);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Over an element, as its child: `f` with where a touch's long press started on it, as a phone's browser fires
    /// `contextmenu` on a long press (what a right click opens). Its part of the element that shows takes it, if nothing
    /// is over it.
    pub fn long_press(
        f: impl Fn(gpui::Point<Pixels>, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        let f = std::rc::Rc::new(f);
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let f = f.clone();
                window.on_mouse_event(move |e: &gpui::LongPressEvent, phase, window, cx| {
                    if phase.bubble()
                        && e.phase == gpui::TouchPhase::Started
                        && !window.default_prevented()
                        && hitbox.is_hovered_at(e.start_position, window)
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                        f(e.start_position, window, cx);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub fn get(&self, key: &str) -> Option<Bounds<Pixels>> {
        self.0.borrow().get(key).copied()
    }

    pub fn all(&self) -> Vec<(String, Bounds<Pixels>)> {
        self.0
            .borrow()
            .iter()
            .map(|(k, b)| (k.clone(), *b))
            .collect()
    }

    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}

//! A project to pick among others, as a button with its key and name (New task's "Also in", AlsoIn.tsx; HE-138's
//! projects a new subject reads, NewSubject.tsx): pressed while it's picked.

use gpui::prelude::*;
use gpui::{App, ClickEvent, IntoElement, SharedString, Window, div, px};
use huntaway_protocol::domain::Project;
use huntaway_widgets::text::TextStyles as _;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};

/// Project `p`'s button, named `<id>-<its id>`; `full`: why no more can be picked, when none can (one picked still can
/// be unpicked).
pub fn project_chip(
    id: &str,
    p: &Project,
    on: bool,
    full: Option<String>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let full = full.filter(|_| !on);
    let off = full.is_some();
    let title = full.unwrap_or_else(|| p.repo_path.clone());
    div()
        .id(SharedString::from(format!("{id}-{}", p.id)))
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                .pressed(on)
                .disabled(off)
                .title(title.clone()),
        ))
        .tooltip(huntaway_widgets::tooltip::text(title))
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .max_w(px(224.))
        .px(px(6.))
        .rounded(px(6.))
        .border_1()
        .text_px(12.)
        .map(|d| {
            if on {
                d.border_color(alpha(theme::accent(), 0.5))
                    .bg(alpha(theme::accent(), 0.15))
                    .text_color(theme::fg())
            } else {
                d.border_color(theme::line())
                    .text_color(theme::muted())
                    .hover(|s| s.border_color(theme::line_strong()).text_color(theme::fg()))
            }
        })
        .when(off, |d| d.opacity(0.4))
        .when(!off, |d| {
            huntaway_widgets::focus::button(d)
                .cursor_pointer()
                .on_click(on_click)
        })
        .when(on, |d| d.child(icon(Icon::Check, 11., theme::accent())))
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO)
                .text_px(11.)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(p.key.clone())),
        )
        .child(div().truncate().child(huntaway_a11y::text(p.name.clone())))
}

//! Help.tsx: a ? beside a label, for what would otherwise be a line of text under the field. Its help shows while
//! the pointer is on it (or on the help), and a click keeps it open until a press outside it or Escape, which is how it
//! opens on a touch screen. Escape closes it wherever the keyboard is, ahead of anything else (a dialog it's in stays
//! open), as useDismiss's listener on the document does. The help is placed under the ? (or above it, when there's no
//! room under), 10px to its left and kept 8px inside the window, from where the ? is in the frame it's drawn in: a ?
//! that moved (a line came in above it) doesn't have its help over its new place for a frame, taking a press meant
//! for the ?.

use gpui::{
    Anchor, AnchoredPositionMode, AnyElement, App, Bounds, ElementId, IntoElement, ParentElement,
    RenderOnce, SharedString, Window, anchored, div, point, prelude::*, px, size,
};
use smallvec::SmallVec;

use crate::a11y::A11yExt as _;
use crate::popover::{Measured, layer};
use crate::text::TextStyles;
use crate::theme;
use crate::{Icon, icon};

/// How it's shown: while hovered, or pinned by a click.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    No,
    Hover,
    Pinned,
}

pub struct HelpState {
    pub shown: Shown,
    /// Its ?'s focus, which a click gives it.
    focus: gpui::FocusHandle,
    /// Escape while it's open, before the focused element's keys (see the module).
    _escape: gpui::Subscription,
    on_button: bool,
    on_help: bool,
    button: Measured,
}

impl HelpState {
    fn hover(&mut self) {
        let hovered = self.on_button || self.on_help;
        self.shown = match (self.shown, hovered) {
            (Shown::No, true) => Shown::Hover,
            (Shown::Hover, false) => Shown::No,
            (s, _) => s,
        };
    }
}

/// A ? that explains `label` with its children.
#[derive(IntoElement)]
pub struct Help {
    id: ElementId,
    label: SharedString,
    children: SmallVec<[AnyElement; 2]>,
    pinned: bool,
}

impl Help {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            children: SmallVec::new(),
            pinned: false,
        }
    }

    /// Opens it pinned, as a click does (for the gallery).
    pub fn pinned(mut self) -> Self {
        self.pinned = true;
        self
    }
}

impl ParentElement for Help {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

/// The help's text: `text-[12px] leading-relaxed text-muted`, its paragraphs 6px apart.
pub fn help_panel(children: impl IntoIterator<Item = AnyElement>) -> gpui::Div {
    div().w(px(320.)).py(px(6.)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::panel_2())
            .px(px(12.))
            .py(px(8.))
            .text_px(12.)
            .leading(1.625)
            .text_color(theme::muted())
            .shadow(theme::shadow_xl(0.5))
            .children(children),
    )
}

/// `<code>` in a help: the mono at 11.5px in the text colour.
pub fn code(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .mono()
        .text_px(11.5)
        .text_color(theme::fg())
        .child(text.into())
}

impl RenderOnce for Help {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pinned = self.pinned;
        let state = window.use_keyed_state(self.id.clone(), cx, move |window, cx| {
            let me = cx.entity().downgrade();
            let own = window.window_handle();
            let escape = cx.intercept_keystrokes(move |e, window, cx| {
                if e.keystroke.key != "escape" || window.window_handle() != own {
                    return;
                }
                let _ = me.update(cx, |s: &mut HelpState, cx| {
                    if s.shown != Shown::No {
                        s.shown = Shown::No;
                        cx.stop_propagation();
                        cx.notify();
                    }
                });
            });
            HelpState {
                shown: if pinned { Shown::Pinned } else { Shown::No },
                focus: cx.focus_handle(),
                _escape: escape,
                on_button: false,
                on_help: false,
                button: Measured::default(),
            }
        });
        let s = state.read(cx);
        let open = s.shown != Shown::No;
        let button = s.button.clone();
        let focus = s.focus.clone();
        let label = self.label.clone();
        div()
            .id(self.id.clone())
            .track_focus(&focus)
            .relative()
            .flex()
            .flex_none()
            .size(px(16.))
            .items_center()
            .justify_center()
            .rounded_full()
            .tab_index(0)
            .focus_visible(|s| s.shadow(vec![theme::ring(theme::alpha(theme::accent(), 0.4), 2.)]))
            .aria_label(SharedString::from(format!("Help: {label}")))
            .aria_expanded(open)
            .child(button.measure())
            .child(
                icon(
                    Icon::CircleHelp,
                    13.,
                    if open { theme::fg() } else { theme::faint() },
                )
                .group_hover(SharedString::from(format!("help-{}", self.id)), |s| {
                    s.text_color(theme::fg())
                }),
            )
            .group(SharedString::from(format!("help-{}", self.id)))
            .on_hover({
                let state = state.clone();
                move |hovered, _, cx| {
                    state.update(cx, |s, cx| {
                        s.on_button = *hovered;
                        s.hover();
                        cx.notify();
                    })
                }
            })
            .on_click({
                let state = state.clone();
                move |_, window, cx| {
                    let f = state.read(cx).focus.clone();
                    window.focus(&f, cx);
                    state.update(cx, |s, cx| {
                        s.shown = if s.shown == Shown::Pinned {
                            Shown::No
                        } else {
                            Shown::Pinned
                        };
                        cx.notify();
                    })
                }
            })
            .when(open, |d| {
                let on_help = state.clone();
                let out = state.clone();
                let panel = div()
                    .id("help-panel")
                    .role(gpui::Role::Tooltip)
                    .child(crate::a11y::open(crate::a11y::Node::new(
                        crate::a11y::Role::Tooltip,
                    )))
                    .occlude()
                    .on_hover(move |hovered, _, cx| {
                        on_help.update(cx, |s, cx| {
                            s.on_help = *hovered;
                            s.hover();
                            cx.notify();
                        })
                    })
                    .on_mouse_down_out(move |e, _, cx| {
                        // A press on the ? is its own click.
                        if button.get().is_some_and(|b| b.contains(&e.position)) {
                            return;
                        }
                        out.update(cx, |s, cx| {
                            s.shown = Shown::No;
                            cx.notify();
                        })
                    })
                    .child(help_panel(self.children));
                // Over the ?'s box, which the help is attached to as it's laid out in this frame.
                let own = Bounds::new(point(px(0.), px(0.)), size(px(16.), px(16.)));
                d.child(
                    div().absolute().top_0().left_0().size_full().child(layer(
                        3,
                        anchored()
                            .position_mode(AnchoredPositionMode::Local)
                            .attach(own, Anchor::BottomLeft)
                            .anchor(Anchor::TopLeft)
                            .offset(point(px(-10.), px(0.)))
                            .snap_to_window_with_margin(px(8.))
                            .child(panel),
                    )),
                )
            })
            .a11y(
                crate::a11y::Node::new(crate::a11y::Role::Button)
                    .name(SharedString::from(format!("Help: {label}")))
                    .expanded(open),
            )
    }
}

//! Modal.tsx: a dialog over the page, behind a dimmed backdrop; `ModalFooter`, `ErrorBox`, and `ConfirmModal`, which
//! asks before doing something.
//!
//! The focus goes into the dialog as it opens (unless something in it took it), and Tab and Shift+Tab go round its
//! fields and buttons, not the page behind it. Escape closes it (unless something in it, a select's list or a help kept
//! open, took the Escape first), and so does a click on the backdrop that was pressed there too and would lose nothing
//! typed: no text field in it changed since it first had the keyboard (`huntaway_a11y::drafts`, which the fields keep)
//! and nothing in it is marked unsaved (`keep_on_backdrop`). Ctrl+Enter (Cmd+Enter on a Mac) runs `on_submit`. A press in it takes the focus from a
//! field, as on a page: to the button pressed, else to the dialog itself.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, ElementId, FocusHandle, IntoElement, KeyDownEvent, ParentElement,
    Render, RenderOnce, SharedString, Task, Window, div, point, prelude::*, px,
};
use smallvec::SmallVec;

use crate::a11y::{A11yExt as _, Node, Role};
use crate::controls::{Button, IconButton, Toggle};
use crate::text::TextStyles;
use crate::theme::{self, black, tw};
use crate::{Icon, focus};

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// Whether a key press is the submit shortcut: Ctrl+Enter, or Cmd+Enter on a Mac (`isSubmitShortcut`).
pub fn is_submit(e: &KeyDownEvent) -> bool {
    let m = &e.keystroke.modifiers;
    e.keystroke.key == "enter" && (m.control || m.platform)
}

struct ModalState {
    focus: FocusHandle,
    before: Option<FocusHandle>,
    /// The backdrop was pressed (not a drag out of a field), so a release there is a click on it.
    pressed: bool,
    /// Its body's scroll, which the accessibility mirror's scroller follows.
    scroll: gpui::ScrollHandle,
    _open: Open,
    _lost: gpui::Subscription,
}

thread_local! {
    static OPEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts a dialog as open while it's kept: a [`Modal`]'s state while it's drawn, and a dialog's own entity (a
/// [`ConfirmModal`], or one that draws a [`Modal`]) from when it's made, before it's drawn.
pub struct Open;

impl Open {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        OPEN.with(|n| n.set(n.get() + 1));
        Open
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        OPEN.with(|n| n.set(n.get().saturating_sub(1)));
    }
}

/// Whether a dialog is open (as `[data-modal]` on the React page): a press outside a panel then is the dialog's.
pub fn any_open() -> bool {
    OPEN.with(|n| n.get() > 0)
}

thread_local! {
    /// The frame an overlay over the whole page (a dialog, a page shown full screen) was last drawn in.
    static OVERLAY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Notes that an overlay over the whole page is drawn in this frame (a `Modal` does): a click then is on it, not
/// outside a panel under it (`[data-modal]`, which the React task panel's outside clicks leave alone).
pub fn note_overlay() {
    OVERLAY.with(|o| o.set(crate::a11y::frame_number()));
}

/// Whether an overlay over the whole page was drawn in the last frame (see [`note_overlay`]).
pub fn overlay_shown() -> bool {
    let n = crate::a11y::frame_number();
    n > 0 && OVERLAY.with(std::cell::Cell::get) == n
}

/// What's dimmed behind a panel over the page (`absolute inset-0 bg-black/60`): nothing under it hears the mouse or a
/// touch. A GPUI element without `occlude()` lets them through to what it covers, unlike a page's.
pub fn backdrop(id: impl Into<ElementId>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .absolute()
        .inset_0()
        .bg(black(0.6))
        .occlude()
        .child(crate::window_controls::no_drag())
}

/// A dialog titled `title`, `max_width` wide at most (Tailwind's `max-w-lg`, 512px, by default).
#[derive(IntoElement)]
pub struct Modal {
    id: ElementId,
    title: AnyElement,
    /// The title's words, when it's text: the heading's text in the accessibility mirror.
    title_text: Option<SharedString>,
    on_close: Handler,
    on_submit: Option<Handler>,
    max_width: f32,
    keep_on_backdrop: bool,
    children: SmallVec<[AnyElement; 2]>,
    footer: Option<(AnyElement, f32)>,
}

impl Modal {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl crate::controls::IntoLabel,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let (title, title_text) = title.into_label();
        Self {
            id: id.into(),
            title,
            title_text,
            on_close: Rc::new(on_close),
            on_submit: None,
            max_width: 512.,
            keep_on_backdrop: false,
            children: SmallVec::new(),
            footer: None,
        }
    }
    pub fn on_submit(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_submit = Some(Rc::new(f));
        self
    }
    /// `max-w-md` is 448, `max-w-lg` 512, `max-w-2xl` 672…
    pub fn max_width(mut self, px: f32) -> Self {
        self.max_width = px;
        self
    }
    /// Its buttons (and the error above them) at its foot, as `ModalFooter` is: `sticky bottom-0` on the panel, so a
    /// dialog taller than the window scrolls under them. Drawn under the scrolling body, which ends `gap` - 12px under
    /// its content (the gap the form has before its footer, less the footer's `-mt-3`).
    pub fn footer(mut self, footer: impl IntoElement, gap: f32) -> Self {
        self.footer = Some((footer.into_any_element(), gap));
        self
    }
    /// Something other than a text field's words would be lost (React's `data-draft`): a click on the backdrop doesn't
    /// close it (Escape and × still do), as none does once a field in it has changed.
    pub fn keep_on_backdrop(mut self, keep: bool) -> Self {
        self.keep_on_backdrop = keep;
        self
    }
}

impl ParentElement for Modal {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

impl RenderOnce for Modal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        note_overlay();
        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            let focus = cx.focus_handle();
            // What had the focus before the dialog, to give it back as the dialog closes.
            let before = window.focused(cx);
            // Into the dialog, unless a field in it takes it as it's drawn.
            let f = focus.clone();
            window.defer(cx, move |window, cx| {
                if !f.contains_focused(window, cx) {
                    window.focus(&f, cx);
                }
            });
            ModalState {
                focus,
                before,
                pressed: false,
                scroll: gpui::ScrollHandle::new(),
                _open: Open::new(),
                // What had the focus is gone (a chip's × that took the chip out, a button disabled while it works): the
                // dialog's keys still work, as Modal.tsx's on the window do.
                _lost: cx.on_focus_lost(window, |s: &mut ModalState, window, cx| {
                    if let Some(f) = window.focus_lost_restore_target(cx)
                        && s.focus.contains(&f, window)
                    {
                        window.focus(&f, cx);
                    }
                }),
            }
        });
        let focus_handle = state.read(cx).focus.clone();
        let scroll = state.read(cx).scroll.clone();
        let narrow = crate::narrow(window);
        let viewport = window.viewport_size();
        // Closing gives the focus back to what had it before the dialog (if it's still there), as it was in the dialog.
        let close: Handler = {
            let state = state.clone();
            let on_close = self.on_close.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let s = state.read(cx);
                if s.focus.contains_focused(window, cx)
                    && let Some(before) = s.before.clone().filter(|b| b.is_rendered(window))
                {
                    window.focus(&before, cx);
                }
                on_close(window, cx);
            })
        };
        let on_close = close.clone();
        let on_submit = self.on_submit.clone();
        let close_button = close.clone();
        let backdrop_close = close;
        let drafts = focus_handle.clone();
        let keep = self.keep_on_backdrop;

        let pressed_focus = focus_handle.clone();
        let title_id = format!("{}-title", self.id);
        let dialog = div()
            .id("dialog")
            .role(gpui::Role::Dialog)
            .track_focus(&focus_handle)
            .flex()
            .flex_col()
            .max_h_full()
            .w_full()
            .max_w(px(self.max_width))
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .shadow(theme::shadow_2xl(0.5))
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    on_close(window, cx);
                } else if let Some(submit) = &on_submit
                    && is_submit(e)
                {
                    cx.stop_propagation();
                    submit(window, cx);
                }
            })
            // A press in the dialog isn't one on the backdrop. What takes the focus of its own has taken it by now; a
            // press on anything else takes it from a field, to the dialog's box (its `tabIndex={-1}`), which still has
            // the dialog's keys. GPUI's own listener for that comes after this one, so it wouldn't hear the press.
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
                if !window.default_prevented() {
                    window.focus(&pressed_focus, cx);
                    window.prevent_default();
                }
                cx.stop_propagation();
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(theme::line())
                    .px(px(16.))
                    .py(px(12.))
                    .child(
                        div().text_px(14.).semibold().child(self.title).a11y(
                            Node::new(Role::Heading(2))
                                .attr("id", title_id.clone())
                                .map_text(self.title_text.clone()),
                        ),
                    )
                    .child(
                        div().when(narrow, |d| d.mr(px(-4.))).child(
                            IconButton::new("close", Icon::X, 15.)
                                .title("Close")
                                .on_click(move |_, window, cx| close_button(window, cx)),
                        ),
                    ),
            )
            // No taller than the window: what doesn't fit scrolls, under the title.
            .child(
                div()
                    .id("dialog-body")
                    .child(crate::a11y::open(
                        Node::new(Role::Generic)
                            .attr("class", "overflow-y-auto")
                            .scroll_handle(&scroll),
                    ))
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(
                        div()
                            .p(px(if narrow { 12. } else { 16. }))
                            .when_some(self.footer.as_ref().map(|f| f.1), |d, gap| {
                                d.pb(px((gap - 12.).max(0.)))
                            })
                            .children(self.children),
                    )
                    .child(crate::a11y::close_scroller()),
            )
            .children(self.footer.map(|(f, _)| {
                div()
                    .flex_none()
                    .bg(theme::panel())
                    .px(px(if narrow { 12. } else { 16. }))
                    .pt(px(12.))
                    .pb(px(if narrow { 12. } else { 16. }))
                    .child(f)
            }));
        let dialog = focus::trap(dialog, &focus_handle).a11y(
            Node::new(Role::Dialog)
                .attr("aria-modal", "true")
                .attr("aria-labelledby", title_id),
        );

        let pressed = state.clone();
        let released = state.clone();
        // Its helps, lists and menus are over it (`layer`).
        crate::popover::layer(
            10,
            gpui::anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id(self.id)
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_start()
                    .justify_center()
                    .bg(black(0.6))
                    .p(px(if narrow { 8. } else { 16. }))
                    .pt(if narrow {
                        px(8.)
                    } else {
                        viewport.height * 0.1
                    })
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                        pressed.update(cx, |s, _| s.pressed = true)
                    })
                    .on_click(move |_, window, cx| {
                        let was = released.update(cx, |s, _| std::mem::take(&mut s.pressed));
                        if was && !keep && !crate::a11y::drafts::within(&drafts, window) {
                            backdrop_close(window, cx);
                        }
                    })
                    .child(dialog)
                    .a11y(Node::new(Role::Generic).attr("data-modal", "")),
            ),
        )
    }
}

/// A dialog's buttons, with the error above them (`ModalFooter`).
pub fn modal_footer() -> gpui::Div {
    div()
        .relative()
        .child(crate::a11y::open(
            Node::new(Role::Generic).attr("class", "space-y-3"),
        ))
        .flex()
        .flex_col()
        .gap(px(12.))
}

/// A red box with an error in it (`ErrorBox`).
pub fn error_box(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .rounded(px(4.))
        .bg(theme::alpha(tw::red_500(), 0.1))
        .p(px(8.))
        .text_px(11.5)
        .text_color(tw::red_300())
        .child(crate::a11y::text(text))
}

/// What a confirmation's action runs: it closes once that has done, or shows why it failed.
pub type OnConfirm = Rc<dyn Fn(&mut Window, &mut App) -> Task<Result<(), String>>>;

/// Paragraphs of a confirmation that aren't plain text, or change while it's open.
pub type Paragraphs = Rc<dyn Fn(&App) -> Vec<AnyElement>>;

/// Asks before doing something (`ConfirmModal`): Cancel, or `action`, which runs `on_confirm` with its button disabled
/// meanwhile. `danger` makes it red, for something that deletes or can't be undone.
pub struct ConfirmModal {
    pub title: SharedString,
    pub body: Vec<SharedString>,
    /// Drawn after `body`.
    paragraphs: Option<Paragraphs>,
    /// The switches under them, each with whether it's on, which `on_confirm` reads.
    toggles: Vec<(SharedString, Rc<Cell<bool>>)>,
    pub action: SharedString,
    pub danger: bool,
    pub max_width: f32,
    on_confirm: OnConfirm,
    on_close: Handler,
    busy: bool,
    error: Option<String>,
    _open: Open,
}

impl ConfirmModal {
    pub fn new(
        title: impl Into<SharedString>,
        body: Vec<SharedString>,
        action: impl Into<SharedString>,
        on_confirm: impl Fn(&mut Window, &mut App) -> Task<Result<(), String>> + 'static,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            body,
            paragraphs: None,
            toggles: vec![],
            action: action.into(),
            danger: false,
            max_width: 448.,
            on_confirm: Rc::new(on_confirm),
            on_close: Rc::new(on_close),
            busy: false,
            error: None,
            _open: Open::new(),
        }
    }

    /// Paragraphs after its body, made as it's drawn.
    pub fn paragraphs(mut self, f: impl Fn(&App) -> Vec<AnyElement> + 'static) -> Self {
        self.paragraphs = Some(Rc::new(f));
        self
    }

    /// A switch under its body, kept in `on`.
    pub fn toggle(mut self, label: impl Into<SharedString>, on: Rc<Cell<bool>>) -> Self {
        self.toggles.push((label.into(), on));
        self
    }

    /// `max-w-lg` (512) and the like, for a body that needs the room.
    pub fn wide(mut self, max_width: f32) -> Self {
        self.max_width = max_width;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Shows `error` as a failed confirmation does (for the gallery).
    pub fn with_error(mut self, error: impl Into<String>) -> Self {
        self.error = Some(error.into());
        self
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let run = (self.on_confirm)(window, cx);
        // Detached: what was confirmed goes on with the dialog closed. A call let go of is stopped on its host, wherever
        // it has got to.
        cx.spawn_in(window, async move |this, cx| {
            let result = run.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(()) => (this.on_close)(window, cx),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for ConfirmModal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_close = self.on_close.clone();
        let cancel = self.on_close.clone();
        let this = cx.entity();
        let submit = this.clone();
        let busy = self.busy;
        Modal::new(
            "confirm",
            crate::a11y::text(self.title.clone()),
            move |window, cx| on_close(window, cx),
        )
        .max_width(self.max_width)
        .on_submit(move |window, cx| submit.update(cx, |m, cx| m.confirm(window, cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .text_px(13.)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .text_color(theme::muted())
                        .children(
                            self.body
                                .iter()
                                .map(|p| div().child(crate::a11y::text(p.clone()))),
                        )
                        .children(self.paragraphs.clone().map(|f| f(cx)).unwrap_or_default())
                        .children(self.toggles.iter().enumerate().map(|(i, (label, on))| {
                            let (this, kept) = (this.clone(), on.clone());
                            div().flex().child(
                                Toggle::new(("confirm-toggle", i), on.get(), label.clone())
                                    .on_change(move |v, _, cx| {
                                        kept.set(v);
                                        this.update(cx, |_, cx| cx.notify());
                                    }),
                            )
                        })),
                )
                .child(
                    modal_footer()
                        .children(self.error.clone().map(error_box))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    Button::new("cancel")
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(move |_, window, cx| cancel(window, cx)),
                                )
                                .child(
                                    Button::new("confirm")
                                        .variant(if self.danger {
                                            crate::controls::Variant::Danger
                                        } else {
                                            crate::controls::Variant::Primary
                                        })
                                        .disabled(busy)
                                        .when(busy, |b| {
                                            b.child(crate::loading::spinner(13., theme::fg()))
                                        })
                                        .label(self.action.clone())
                                        .on_click(move |_, window, cx| {
                                            this.update(cx, |m, cx| m.confirm(window, cx))
                                        }),
                                ),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Context, FocusHandle, Modifiers, Render, TestAppContext, VisualTestContext};

    use super::*;

    /// A dialog with a field (an element with a focus handle), a hand-drawn button under it and room under that.
    struct Form {
        field: FocusHandle,
        pressed: usize,
        sent: usize,
        closed: usize,
        /// The "remove" button took itself out.
        gone: bool,
    }

    impl Render for Form {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (close, send) = (cx.entity(), cx.entity());
            div().size_full().child(
                Modal::new("form", "Form", move |_, cx| {
                    close.update(cx, |f, _| f.closed += 1)
                })
                .on_submit(move |_, cx| send.update(cx, |f, _| f.sent += 1))
                .child(
                    div()
                        .h(px(40.))
                        .track_focus(&self.field)
                        .debug_selector(|| "field".into()),
                )
                .child(
                    focus::button(div().id("button"))
                        .h(px(40.))
                        .debug_selector(|| "button".into())
                        .on_click(cx.listener(|f, _, _, _| f.pressed += 1)),
                )
                .when(!self.gone, |m| {
                    m.child(
                        focus::button(div().id("remove"))
                            .h(px(40.))
                            .debug_selector(|| "remove".into())
                            .on_click(cx.listener(|f, _, _, cx| {
                                f.gone = true;
                                cx.notify();
                            })),
                    )
                })
                .child(div().h(px(40.)).debug_selector(|| "room".into())),
            )
        }
    }

    fn press(what: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(what).expect("drawn").center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_press_takes_the_focus_from_the_field_and_the_dialog_keeps_its_keys(
        cx: &mut TestAppContext,
    ) {
        let (form, cx) = cx.add_window_view(|_, cx| Form {
            field: cx.focus_handle(),
            pressed: 0,
            sent: 0,
            closed: 0,
            gone: false,
        });
        cx.run_until_parked();
        let field = form.read_with(cx, |f, _| f.field.clone());
        let focused = |cx: &mut VisualTestContext| cx.update(|w, _| field.is_focused(w));
        let counts =
            |cx: &mut VisualTestContext| form.read_with(cx, |f, _| (f.pressed, f.sent, f.closed));

        press("field", cx);
        assert!(focused(cx));
        press("button", cx);
        assert!(!focused(cx));
        assert_eq!(counts(cx), (1, 0, 0));
        // Ctrl+Enter sends the form, without pressing the button.
        cx.simulate_keystrokes("ctrl-enter");
        assert_eq!(counts(cx), (1, 1, 0));
        // So it does once the button pressed is gone.
        press("remove", cx);
        assert!(cx.debug_bounds("remove").is_none());
        cx.simulate_keystrokes("ctrl-enter");
        assert_eq!(counts(cx), (1, 2, 0));

        press("field", cx);
        assert!(focused(cx));
        press("room", cx);
        assert!(!focused(cx));
        cx.simulate_keystrokes("ctrl-enter");
        cx.simulate_keystrokes("escape");
        assert_eq!(counts(cx), (1, 3, 1));
    }

    /// A button with a backdrop over it, until that's pressed.
    #[derive(Default)]
    struct Covered {
        open: bool,
        pressed: usize,
    }

    impl Render for Covered {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("under")
                        .size(px(40.))
                        .debug_selector(|| "under".into())
                        .on_click(cx.listener(|c, _, _, _| c.pressed += 1)),
                )
                .when(self.open, |d| {
                    d.child(backdrop("over").on_click(cx.listener(|c, _, _, cx| {
                        c.open = false;
                        cx.notify();
                    })))
                })
        }
    }

    #[gpui::test]
    fn a_press_on_a_backdrop_is_not_one_on_what_it_covers(cx: &mut TestAppContext) {
        let (covered, cx) = cx.add_window_view(|_, _| Covered {
            open: true,
            ..Covered::default()
        });
        cx.run_until_parked();
        press("under", cx);
        covered.read_with(cx, |c, _| assert_eq!((c.open, c.pressed), (false, 0)));
        press("under", cx);
        covered.read_with(cx, |c, _| assert_eq!(c.pressed, 1));
    }

    /// Closed while what it confirmed is on its way (Escape, or the page left): that goes on to its end.
    #[gpui::test]
    fn what_was_confirmed_goes_on_with_the_dialog_gone(cx: &mut TestAppContext) {
        let done = Rc::new(Cell::new(false));
        let took = Duration::from_secs(1);
        let window = cx.add_empty_window();
        let modal = window.update(|_, cx| {
            let done = done.clone();
            cx.new(|_| {
                ConfirmModal::new(
                    "Delete task",
                    vec![],
                    "Delete",
                    move |_, cx| {
                        let done = done.clone();
                        cx.spawn(async move |cx| {
                            cx.background_executor().timer(took).await;
                            done.set(true);
                            Ok(())
                        })
                    },
                    |_, _| panic!("it's closed already"),
                )
            })
        });
        window.update(|w, cx| modal.update(cx, |m, cx| m.confirm(w, cx)));
        let gone = modal.downgrade();
        drop(modal);
        window.run_until_parked();
        assert!(gone.upgrade().is_none() && !done.get());
        window.executor().advance_clock(took);
        window.run_until_parked();
        assert!(done.get());
    }
}

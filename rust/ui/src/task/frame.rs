//! Where an open task is drawn (TaskView.tsx's `TaskPanel` and `TaskModal`): the route's task (`?task=<id>`) in a dialog
//! over the board as it opens (HE-30), collapsed into a side panel beside it (`&side`), over the whole screen in the
//! narrow layout; and a task opened over any page (`?modal=<id>`) in a dialog of its own.
//!
//! The shell puts a [`TaskPanel`] over the window (it covers it, as the React panel's `fixed` dialog does) and tells it
//! how far from the window's left the page's content starts ([`TaskPanel::set_content_left`]: the sidebar's width),
//! which the side panel's width is half of the rest of.
//!
//! Not as the React one: the backdrop isn't blurred (GPUI has no backdrop blur), and the panel doesn't slide in.

use gpui::{
    AppContext, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Render, Styled, Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::Client;
use huntaway_client::route::Router;
use huntaway_client::storage::Store;
use huntaway_widgets::theme::{self, black};
use huntaway_widgets::window_controls;

use super::{Mode, TaskView};

/// The route's open task, in its frame.
pub struct TaskPanel {
    client: Client,
    router: Router,
    store: Option<Store>,
    /// The panel's task's view, and the dialog's (`?modal=`).
    panel: Option<Entity<TaskView>>,
    modal: Option<Entity<TaskView>>,
    content_left: f32,
    focus: FocusHandle,
    on_drawn: Option<Box<dyn FnOnce()>>,
    /// Shows the route's task whatever page it's on (the task page), not only over a board.
    pub any_page: bool,
    /// Where the page was when the mouse was pressed outside the side panel (see its `on_mouse_up_out`).
    pressed_from: Option<String>,
    /// The task the panel shows: when it changes (another, or none), a subagent's thread shown in it is left, so
    /// the task opens again on its main thread (Thread.tsx's subagent view is the open panel's).
    shown_task: Option<String>,
    _follow: gpui::Task<()>,
}

impl TaskPanel {
    pub fn new(
        client: Client,
        router: Router,
        store: Option<Store>,
        cx: &mut Context<Self>,
    ) -> Self {
        let location = router.location.clone();
        let board = client.board().clone();
        let follow = cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = futures::stream::select(location.changes(), board.changes());
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        // Escape with nothing focused (the button pressed last went with the frame it was in) closes it too, as the
        // page's Escape does (TaskPanel's, on the window).
        cx.observe_keystrokes(|this, e, window, cx| {
            if e.keystroke.key == "escape"
                && window.focused(cx).is_none()
                && (this.panel.is_some() || this.modal.is_some())
                && !crate::thread::agents::escape(cx)
            {
                this.close(this.modal.is_some());
            }
        })
        .detach();
        Self {
            client,
            router,
            store,
            panel: None,
            modal: None,
            content_left: 240.,
            focus: cx.focus_handle(),
            on_drawn: None,
            any_page: false,
            pressed_from: None,
            shown_task: None,
            _follow: follow,
        }
    }

    /// Where the page's content starts from the window's left (the sidebar's width; 0 in the narrow layout).
    pub fn set_content_left(&mut self, left: f32, cx: &mut Context<Self>) {
        if self.content_left != left {
            self.content_left = left;
            cx.notify();
        }
    }

    /// Calls `f` once the route's task is drawn (the web build marks the page for scripts/ui-compare.mjs).
    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    /// The view for `task_id` in `slot`, made again for another task and told its mode.
    fn view_for(
        &mut self,
        modal: bool,
        task_id: &str,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TaskView> {
        let slot = if modal {
            &mut self.modal
        } else {
            &mut self.panel
        };
        if let Some(v) = slot
            && v.read(cx).task_id() == task_id
        {
            v.update(cx, |v, cx| v.set_mode(mode, cx));
            return v.clone();
        }
        let (client, router, store) =
            (self.client.clone(), self.router.clone(), self.store.clone());
        let id = task_id.to_owned();
        let v = cx.new(|cx| TaskView::new(client, Some(router), store, id, mode, window, cx));
        if !modal {
            window.focus(&self.focus, cx);
        }
        let slot = if modal {
            &mut self.modal
        } else {
            &mut self.panel
        };
        *slot = Some(v.clone());
        v
    }

    /// Where the page is (its path and query).
    fn href(&self) -> String {
        self.router
            .location
            .with(|l| format!("{}{}", l.pathname, l.search))
    }

    /// Whether a click outside the side panel leaves it open: a task's dialog is open over the page, or a field in it
    /// holds something unsaved (React's `[data-task-modal]` and `[data-draft]`; a dialog the click opens is left to the
    /// page it's on).
    fn keeps(&self, cx: &gpui::App) -> bool {
        self.modal.is_some()
            || self
                .panel
                .as_ref()
                .is_some_and(|v| v.read(cx).has_draft(cx))
    }

    fn close(&self, modal: bool) {
        if modal {
            self.router.close_task_modal(false);
        } else {
            self.router.close_task(false);
        }
    }
}

impl Render for TaskPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = huntaway_widgets::narrow(window);
        let viewport = window.viewport_size();
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let route = self.router.route();
        let panel = self
            .router
            .panel()
            .filter(|_| self.any_page || huntaway_client::route::has_panel(&route));
        let modal_id = self.router.task_modal();
        let mut root = div()
            .id("task-frame")
            .absolute()
            .inset_0()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                // Escape is left to a field being typed in (TaskPanel's).
                if e.keystroke.key != "escape"
                    || window
                        .context_stack()
                        .iter()
                        .any(|c| c.contains("TextInput"))
                {
                    return;
                }
                cx.stop_propagation();
                // An open Agents list closes, a subagent's thread goes back, before the task closes.
                if crate::thread::agents::escape(cx) {
                    return;
                }
                this.close(this.modal.is_some());
            }));
        let shown = panel.as_ref().map(|p| p.task_id.clone());
        if shown != self.shown_task {
            self.shown_task = shown;
            crate::thread::leave_subagent(cx);
        }
        let Some(panel) = panel else {
            self.panel = None;
            return self.with_modal(root, modal_id, vw, vh, narrow, window, cx);
        };
        let mode = if panel.expanded {
            Mode::Expanded
        } else {
            Mode::Panel
        };
        let view = self.view_for(false, &panel.task_id, mode, window, cx);
        if self.on_drawn.is_some()
            && self
                .client
                .board()
                .with(|b| super::model::find_task(b, &panel.task_id).is_some())
        {
            let drawn = self.on_drawn.take();
            window.on_next_frame(move |_, _| {
                if let Some(f) = drawn {
                    f();
                }
            });
        }
        // The width it's given inside the frame's borders.
        let content = (vw - self.content_left).max(0.);
        let side_w = (content / 2.).max((content - 48.).min(480.));
        let inner = if narrow {
            vw
        } else if panel.expanded {
            dialog_width(vw) - 2.
        } else {
            side_w - 1.
        };
        view.update(cx, |v, _| v.set_frame_width(Some(inner)));
        let frame = self.pressable(cx);
        if narrow {
            root = root.child(
                frame
                    .absolute()
                    .inset_0()
                    .child(view)
                    .a11y(frame_node("animate-slide-in-right absolute inset-0 z-30")),
            );
        } else if panel.expanded {
            let this = cx.entity();
            root = root
                .child(
                    div()
                        .id("backdrop")
                        .absolute()
                        .inset_0()
                        .bg(black(0.6))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            this.read(cx).close(false)
                        })
                        .child(window_controls::no_drag()),
                )
                .child(dialog(frame, vw, vh, window, cx).occlude().child(view).a11y(frame_node(
                    "fixed inset-3 z-40 mx-auto max-w-[1400px] overflow-hidden rounded-xl border border-line shadow-2xl shadow-black/50 md:inset-x-10 md:top-[max(2rem,env(titlebar-area-height,0px))] md:bottom-8",
                )));
        } else {
            // `absolute top-12 right-0 bottom-0 w-1/2 min-w-[min(100%-3rem,480px)]` of the page's content.
            let w = side_w;
            let this = cx.entity();
            root = root.child(
                frame
                    .id("side-panel")
                    .absolute()
                    .top(px(48.))
                    .right_0()
                    .bottom_0()
                    .w(px(w))
                    .border_l_1()
                    .border_color(theme::line())
                    .shadow(theme::shadow_2xl(0.5))
                    .occlude()
                    // A click outside closes it (TaskPanel's), unless it opened another task or page or a dialog, or
                    // there's something unsaved in it: pressed outside, where from; once the click is done, closed if
                    // that's still where it is.
                    .on_mouse_down_out({
                        let this = this.clone();
                        move |e, _, cx| {
                            // A click in a dialog over the page (one of the task's, a page full screen) isn't
                            // outside it.
                            let from = (e.button == MouseButton::Left
                                && !huntaway_widgets::modal::overlay_shown())
                                .then(|| this.read(cx).keeps(cx))
                                .filter(|keep| !keep)
                                .map(|_| this.read(cx).href());
                            this.update(cx, |p, _| p.pressed_from = from);
                        }
                    })
                    .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                        let Some(from) = this.update(cx, |p, _| p.pressed_from.take()) else {
                            return;
                        };
                        let this = this.clone();
                        // After what the click does (a card's click opens its task as the mouse comes up).
                        cx.defer(move |cx| {
                            let me = this.read(cx);
                            if me.href() == from
                                && !me.keeps(cx)
                                && !huntaway_widgets::modal::any_open()
                            {
                                me.close(false);
                            }
                        });
                    })
                    .child(view)
                    .a11y(frame_node(
                        "animate-slide-in-right absolute top-12 right-0 bottom-0 z-30 w-1/2 min-w-[min(100%-3rem,480px)] border-l border-line shadow-2xl shadow-black/50",
                    )),
            );
        }
        self.with_modal(root, modal_id, vw, vh, narrow, window, cx)
    }
}

/// The mirror's node for the panel's box, with the React element's classes (TaskPanel's, which checks read).
fn frame_node(class: &'static str) -> Node {
    Node::new(Role::Generic)
        .key("task-panel")
        .attr("class", class)
}

/// The dialog's width in a window `vw` wide.
fn dialog_width(vw: f32) -> f32 {
    let ix = if vw >= 768. { 40. } else { 12. };
    (vw - 2. * ix).min(1400.)
}

/// The dialog's box: `fixed inset-3 md:inset-x-10 md:top-[max(2rem,env(titlebar-area-height,0px))] md:bottom-8 mx-auto
/// max-w-[1400px] rounded-xl border shadow-2xl`.
fn dialog(
    frame: gpui::Div,
    vw: f32,
    vh: f32,
    window: &Window,
    cx: &gpui::App,
) -> gpui::Stateful<gpui::Div> {
    let iy = if vw >= 768. { 32. } else { 12. };
    // Under the desktop app's window buttons (HE-140).
    let top = if vw >= 768. {
        window_controls::below_buttons(iy, window, cx)
    } else {
        iy
    };
    let w = dialog_width(vw);
    frame
        .id("task-dialog")
        .absolute()
        .left(px(((vw - w) / 2.).round()))
        .top(px(top))
        .w(px(w))
        .h(px(vh - top - iy))
        .rounded(px(12.))
        .border_1()
        .border_color(theme::line())
        .shadow(theme::shadow_2xl(0.5))
}

impl TaskPanel {
    /// The box of a task's frame. A press in it that nothing in it took the keyboard for gives it the keyboard, as one
    /// in the page takes it from a field (which is then saved), so Escape closes it. (What's on it is in front of the
    /// frame's root, whose own listener for that doesn't hear the press.)
    fn pressable(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .bg(theme::bg())
            .min_w_0()
            .overflow_hidden()
            .on_any_mouse_down(cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                let left = e.button == MouseButton::Left && !window.default_prevented();
                if left || !this.focus.contains_focused(window, cx) {
                    window.focus(&this.focus, cx);
                }
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn with_modal(
        &mut self,
        root: gpui::Stateful<gpui::Div>,
        modal_id: Option<String>,
        vw: f32,
        vh: f32,
        narrow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(id) = modal_id else {
            self.modal = None;
            return root.into_any_element();
        };
        let view = self.view_for(true, &id, Mode::Modal, window, cx);
        view.update(cx, |v, _| {
            v.set_frame_width(Some(if narrow { vw } else { dialog_width(vw) - 2. }))
        });
        let this = cx.entity();
        let frame = self.pressable(cx);
        let boxed = if narrow {
            frame.id("task-modal").absolute().inset_0()
        } else {
            dialog(frame, vw, vh, window, cx)
        };
        // `<div data-task-modal className="fixed inset-0 …">` round the dialog (TaskModal).
        root.child(
            div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("modal-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(black(0.6))
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            this.read(cx).close(true)
                        })
                        .child(window_controls::no_drag()),
                )
                .child(boxed.occlude().child(view).a11y(
                    Node::new(Role::Dialog).name("Task").attr(
                        "class",
                        "fixed inset-3 mx-auto max-w-[1400px] overflow-hidden rounded-xl border border-line bg-bg shadow-2xl shadow-black/50 md:inset-x-10 md:top-[max(2rem,env(titlebar-area-height,0px))] md:bottom-8",
                    ),
                ))
                .a11y(
                    Node::new(Role::Generic)
                        .key("task-modal")
                        .attr("data-task-modal", "")
                        .attr("class", "fixed inset-0 z-50 bg-black/60"),
                ),
        )
        .into_any_element()
    }
}

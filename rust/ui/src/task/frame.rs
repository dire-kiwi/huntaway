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
use huntaway_client::Client;
use huntaway_client::route::Router;
use huntaway_client::storage::Store;
use huntaway_widgets::theme::{self, black};

use super::{Mode, TaskView};
use huntaway_a11y::A11yExt as _;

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
    /// Where the page was when the left button was pressed outside the side panel: the click that ends there closes
    /// it, unless it went somewhere or opened a dialog (TaskView.tsx's click outside).
    press_from: Option<String>,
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
        Self {
            client,
            router,
            store,
            panel: None,
            press_from: None,
            modal: None,
            content_left: 240.,
            focus: cx.focus_handle(),
            on_drawn: None,
            any_page: false,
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
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key != "escape" {
                    return;
                }
                cx.stop_propagation();
                this.close(this.modal.is_some());
            }));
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
        let frame = div().bg(theme::bg()).min_w_0().overflow_hidden();
        if narrow {
            root = root.child(frame.absolute().inset_0().child(view));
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
                        }),
                )
                .child(dialog(frame, vw, vh).occlude().child(view));
        } else {
            // `absolute top-12 right-0 bottom-0 w-1/2 min-w-[min(100%-3rem,480px)]` of the page's content.
            let content = (vw - self.content_left).max(0.);
            let w = (content / 2.).max((content - 48.).min(480.));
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
                    .on_mouse_down_out({
                        let this = this.clone();
                        move |e, _, cx| {
                            // The left button, no dialog open over the page (whose backdrop closes just it).
                            let from = (e.button == MouseButton::Left
                                && !huntaway_widgets::modal::any_open())
                            .then(|| this.read(cx).router.location.get().url());
                            this.update(cx, |p, _| p.press_from = from);
                        }
                    })
                    .on_mouse_up_out(MouseButton::Left, move |_, window, cx| {
                        let Some(from) = this.update(cx, |p, _| p.press_from.take()) else {
                            return;
                        };
                        // Once the click has done what it does.
                        let this = this.clone();
                        window.defer(cx, move |_, cx| {
                            let me = this.read(cx);
                            if me.modal.is_none()
                                && !huntaway_widgets::modal::any_open()
                                && me.router.location.get().url() == from
                            {
                                me.close(false);
                            }
                        });
                    })
                    .child(view),
            );
        }
        self.with_modal(root, modal_id, vw, vh, narrow, window, cx)
    }
}

/// The dialog's box: `fixed inset-3 md:inset-x-10 md:inset-y-8 mx-auto max-w-[1400px] rounded-xl border shadow-2xl`.
fn dialog(frame: gpui::Div, vw: f32, vh: f32) -> gpui::Stateful<gpui::Div> {
    let (ix, iy) = if vw >= 768. { (40., 32.) } else { (12., 12.) };
    let w = (vw - 2. * ix).min(1400.);
    frame
        .id("task-dialog")
        .absolute()
        .left(px(((vw - w) / 2.).round()))
        .top(px(iy))
        .w(px(w))
        .h(px(vh - 2. * iy))
        .rounded(px(12.))
        .border_1()
        .border_color(theme::line())
        .shadow(theme::shadow_2xl(0.5))
}

impl TaskPanel {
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
        let this = cx.entity();
        let frame = div().bg(theme::bg()).min_w_0().overflow_hidden();
        let boxed = if narrow {
            frame.id("task-modal").absolute().inset_0()
        } else {
            dialog(frame, vw, vh)
        };
        // React's `TaskModal`: `[data-task-modal]` round a dialog named "Task".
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
                        }),
                )
                .child(
                    boxed.occlude().child(view).a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Dialog)
                            .name("Task")
                            .attr("aria-modal", "true"),
                    ),
                )
                .a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                        .attr("data-task-modal", ""),
                ),
        )
        .into_any_element()
    }
}

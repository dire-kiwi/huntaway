//! A picture at full size over everything else (Attachments.tsx' `Lightbox`), with a note under it (a generated image's
//! prompt) and its file's name, which downloads it. A press anywhere else closes it, as does Escape, which it takes
//! before the dialog or the task under it: it has the keyboard while it's open. The shell draws it ([`shown`]).

use std::cell::RefCell;

use gpui::{
    App, AppContext, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, ObjectFit,
    ParentElement, Render, SharedString, Styled, Subscription, Window, anchored, div, point,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, black};

use super::kept::{Held, Kept, picture};

pub struct Lightbox {
    held: Held,
    name: SharedString,
    note: Option<SharedString>,
    focus: FocusHandle,
    /// What had the keyboard, to give it back.
    before: Option<FocusHandle>,
    scroll: gpui::ScrollHandle,
    _changes: Subscription,
}

thread_local! {
    static SHOWN: RefCell<Option<Entity<Lightbox>>> = const { RefCell::new(None) };
}

/// The picture open, for the shell to draw over the page.
pub fn shown() -> Option<Entity<Lightbox>> {
    SHOWN.with(|s| s.borrow().clone())
}

/// Shows `kept`, whose file is `name`, with `note` under it.
pub fn open(
    kept: Entity<Kept>,
    name: SharedString,
    note: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    let before = window.focused(cx);
    let lightbox = cx.new(|cx| Lightbox {
        _changes: cx.observe(&kept, |_, _, cx| cx.notify()),
        held: Held(kept),
        name,
        note: note.filter(|n| !n.is_empty()),
        focus: cx.focus_handle(),
        before,
        scroll: gpui::ScrollHandle::new(),
    });
    let focus = lightbox.read(cx).focus.clone();
    window.focus(&focus, cx);
    SHOWN.with(|s| *s.borrow_mut() = Some(lightbox));
    window.refresh();
}

/// A picture `w` by `h` as large as it is, or as fits in `most_w` by `most_h`.
fn fitted((w, h): (f32, f32), most_w: f32, most_h: f32) -> (f32, f32) {
    let scale = (most_w / w).min(most_h / h).min(1.);
    (w * scale, h * scale)
}

impl Lightbox {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = self.before.take().filter(|b| b.is_rendered(window)) {
            window.focus(&before, cx);
        }
        SHOWN.with(|s| *s.borrow_mut() = None);
        window.refresh();
    }

    fn download(&self, cx: &mut Context<Self>) {
        let Some(file) = self.held.0.read(cx).file() else {
            return;
        };
        if !crate::frames::download_bytes(cx, &self.name, file.format().mime_type(), file.bytes()) {
            save_as(&self.name, file, cx);
        }
    }
}

/// Natively, a file where the user says.
#[cfg(not(target_family = "wasm"))]
fn save_as(name: &str, file: std::sync::Arc<gpui::Image>, cx: &mut App) {
    let home = std::env::var_os("HOME").unwrap_or_else(|| ".".into());
    let place = cx.prompt_for_new_path(std::path::Path::new(&home), Some(name));
    cx.background_spawn(async move {
        if let Ok(Ok(Some(path))) = place.await
            && let Err(e) = std::fs::write(&path, file.bytes())
        {
            log::error!("{} wasn't saved: {e}", path.display());
        }
    })
    .detach();
}

#[cfg(target_family = "wasm")]
fn save_as(_: &str, _: std::sync::Arc<gpui::Image>, _: &mut App) {}

impl Render for Lightbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A press on it isn't one outside the task's panel.
        huntaway_widgets::modal::note_overlay();
        let viewport = window.viewport_size();
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        // `max-w-[90vw]`, `max-h-[76vh]` over a note, else `max-h-[90vh]`.
        let most_h = vh * if self.note.is_some() { 0.76 } else { 0.9 };
        let image = self.held.0.read(cx).size().map(|size| {
            let (w, h) = fitted(size, vw * 0.9, most_h);
            div()
                .flex_none()
                .w(px(w))
                .h(px(h))
                .rounded(px(6.))
                .shadow(theme::shadow_2xl(0.25))
                .child(picture(&self.held.0, ObjectFit::Contain, 6.).size_full())
                .a11y(Node::new(Role::Img).attr("alt", self.name.clone()))
        });
        let note = self.note.clone().map(|note| {
            div()
                .id("lightbox-note")
                .flex_none()
                .max_h(px(vh * 0.12))
                .max_w(px(672.))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .text_px(12.5)
                .line_height(px(18.75))
                .text_center()
                .text_color(theme::muted())
                .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                .child(note.clone())
                .a11y(Node::new(Role::Paragraph).text(note))
        });
        let link = div()
            .id("lightbox-download")
            .flex_none()
            .text_px(12.)
            .line_height(px(18.))
            .text_color(theme::muted())
            .hover(|s| s.text_color(theme::fg()))
            .cursor_pointer()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.download(cx)))
            .child(format!("{} · Download", self.name))
            .a11y(
                Node::new(Role::Link)
                    .text(format!("{} · Download", self.name))
                    .attr("download", self.name.clone()),
            );
        // `z-[60]`: over the dialogs.
        huntaway_widgets::popover::layer(
            60,
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .id("lightbox")
                    .track_focus(&self.focus)
                    .occlude()
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .p(px(24.))
                    .bg(black(0.8))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.close(window, cx);
                        }
                    }))
                    .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close(window, cx);
                    }))
                    // `fixed`: over the page's top bar, which doesn't move the window under it (HE-140).
                    .child(huntaway_widgets::window_controls::no_drag())
                    .children(image)
                    .children(note)
                    .child(link)
                    .a11y(Node::new(Role::Generic).key("lightbox")),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::fitted;

    #[test]
    fn a_picture_is_no_larger_than_it_is_nor_than_fits() {
        assert_eq!(fitted((1., 1.), 900., 600.), (1., 1.));
        assert_eq!(fitted((1200., 600.), 900., 600.), (900., 450.));
        assert_eq!(fitted((1200., 1200.), 900., 600.), (600., 600.));
    }
}

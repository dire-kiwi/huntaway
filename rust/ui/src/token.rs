//! The screen a board shows without a token, or with one the server refused (settings/TokenScreen.tsx): a box in the
//! middle of the page asking for it, with a password field and Connect. [`SignIn`] once one is given.

use gpui::{
    Context, Entity, EventEmitter, Focusable, IntoElement, Render, SharedString, Window, div,
    prelude::*, px,
};
use huntaway_editor::{InputEvent, TextInput};
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::{TextStyles, page, with_code};
use huntaway_widgets::{Icon, icon, theme};

/// A token was given (trimmed, not empty).
pub struct SignIn(pub String);

pub struct TokenScreen {
    input: Entity<TextInput>,
    /// Called once it has drawn (the web build marks the page for scripts/ui-compare.mjs).
    on_drawn: Option<Box<dyn FnOnce()>>,
}

impl EventEmitter<SignIn> for TokenScreen {}

impl TokenScreen {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("token")
                .with_password(true)
        });
        // `autoFocus`.
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.subscribe(&input, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Submit(_)) {
                this.submit(cx)
            }
        })
        .detach();
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        Self {
            input,
            on_drawn: None,
        }
    }

    pub fn on_drawn(&mut self, f: impl FnOnce() + 'static) {
        self.on_drawn = Some(Box::new(f));
    }

    fn token(&self, cx: &gpui::App) -> String {
        self.input.read(cx).text().trim().to_string()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let token = self.token(cx);
        if !token.is_empty() {
            cx.emit(SignIn(token));
        }
    }
}

impl Render for TokenScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(f) = self.on_drawn.take() {
            window.on_next_frame(move |_, _| f());
        }
        let empty = self.token(cx).is_empty();
        let this = cx.entity();
        page(div())
            .size_full()
            .bg(theme::bg())
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .child(
                div()
                    .w_full()
                    .max_w(px(384.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .rounded(px(16.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::panel())
                    .p(px(24.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_px(15.)
                            .semibold()
                            .child(icon(Icon::KeyRound, 16., theme::fg()))
                            .child(huntaway_a11y::text("Access token required")),
                    )
                    .child(div().text_px(12.5).child(with_code(
                        &[
                            (false, "Run "),
                            (true, "huntaway token"),
                            (
                                false,
                                " on the server, or open the link it prints at startup.",
                            ),
                        ],
                        theme::muted(),
                        theme::fg(),
                    )))
                    .child(self.input.clone())
                    .child(
                        Button::new("connect")
                            .primary()
                            .full_width()
                            .disabled(empty)
                            .label(SharedString::from("Connect"))
                            .on_click(move |_, _, cx| this.update(cx, |s, cx| s.submit(cx))),
                    ),
            )
            .child(huntaway_widgets::window_controls::strip())
    }
}

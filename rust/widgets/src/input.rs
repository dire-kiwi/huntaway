//! A one-line text field with `Input`'s look, for the forms that come before G1.2's `TextField` (the token screen):
//! typing at its end, Backspace, pasting, Enter to submit ([`Submitted`]). No selection, motions or IME yet.

use gpui::{
    App, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    Render, SharedString, Window, div, prelude::*, px,
};

use crate::controls::field_box;
use crate::theme;

/// Enter was pressed in the field.
pub struct Submitted;

pub struct TextInput {
    value: String,
    placeholder: SharedString,
    /// Shown as dots (`type="password"`).
    masked: bool,
    focus: FocusHandle,
}

impl EventEmitter<Submitted> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            value: String::new(),
            placeholder: placeholder.into(),
            masked: false,
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = value.into();
        cx.notify();
    }

    fn on_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = &k.modifiers;
        match k.key.as_str() {
            "enter" if !m.modified() => {
                cx.stop_propagation();
                cx.emit(Submitted);
            }
            "backspace" => {
                cx.stop_propagation();
                if m.control || m.alt {
                    self.value.clear();
                } else {
                    self.value.pop();
                }
                cx.notify();
            }
            "v" if m.control || m.platform => {
                cx.stop_propagation();
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.value += text.lines().next().unwrap_or_default();
                    cx.notify();
                }
            }
            "c" | "x" if (m.control || m.platform) && !self.masked => {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(self.value.clone()));
                if k.key == "x" {
                    self.value.clear();
                    cx.notify();
                }
            }
            _ => {
                if let Some(c) = k.key_char.as_deref()
                    && !m.control
                    && !m.platform
                    && !c.chars().any(char::is_control)
                {
                    cx.stop_propagation();
                    self.value += c;
                    cx.notify();
                }
            }
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let shown: SharedString = if self.masked {
            "•".repeat(self.value.chars().count()).into()
        } else {
            self.value.clone().into()
        };
        let empty = self.value.is_empty();
        field_box(focused)
            .id("text-input")
            .track_focus(&self.focus)
            .role(gpui::Role::TextInput)
            .aria_placeholder(self.placeholder.clone())
            .cursor_text()
            .h(px(32.))
            .flex()
            .items_center()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key))
            .when(!empty, |d| d.child(div().whitespace_nowrap().child(shown)))
            // The caret, at the end of the text: not blinking, so a screenshot is still.
            .when(focused, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .mr(px(-1.))
                        .h(px(16.))
                        .bg(theme::fg()),
                )
            })
            .when(empty, |d| {
                d.child(
                    div()
                        .text_color(theme::faint())
                        .child(self.placeholder.clone()),
                )
            })
    }
}

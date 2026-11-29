//! Copying text (ui/links.tsx's `copyText`): the page's own way where the web build gives one (the browser's
//! clipboard, whose refusal is no error of the page's), else GPUI's.

use std::rc::Rc;

use gpui::App;

struct Copier(Rc<dyn Fn(&str)>);
impl gpui::Global for Copier {}

/// Sets how the page copies (the web build, at start).
pub fn set_copier(cx: &mut App, f: impl Fn(&str) + 'static) {
    cx.set_global(Copier(Rc::new(f)));
}

/// Puts `text` on the clipboard.
pub fn copy_text(cx: &mut App, text: &str) {
    match cx.try_global::<Copier>() {
        Some(c) => (c.0.clone())(text),
        None => cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string())),
    }
}

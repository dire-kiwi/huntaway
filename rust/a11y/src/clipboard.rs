//! Copying text (ui/links.tsx's `copyText`): the page's own way where the web build gives one, else GPUI's.
//!
//! On the web GPUI's is a bare `navigator.clipboard.writeText`, which plain HTTP has none of (a LAN or Tailscale
//! address): its TypeError unwinds through the wasm with GPUI's `App` borrowed, and nothing on the page works after it.
//! So every view copies with [`copy_text`] (clippy.toml refuses the other), from here as every crate with views has this
//! one.

use std::rc::Rc;

use gpui::App;

struct Copier(Rc<dyn Fn(&str)>);
impl gpui::Global for Copier {}

/// Sets how the page copies (the web build, at start).
pub fn set_copier(cx: &mut App, f: impl Fn(&str) + 'static) {
    cx.set_global(Copier(Rc::new(f)));
}

/// Puts `text` on the clipboard.
#[expect(clippy::disallowed_methods, reason = "natively, GPUI's is the one")]
pub fn copy_text(cx: &mut App, text: &str) {
    match cx.try_global::<Copier>() {
        Some(c) => (c.0.clone())(text),
        None => cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[gpui::test]
    fn copies_the_pages_way_where_it_has_one(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| copy_text(cx, "natively"));
        let clipboard = |cx: &gpui::TestAppContext| cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(clipboard(cx).as_deref(), Some("natively"));

        let copied = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let copied = copied.clone();
            set_copier(cx, move |text| copied.borrow_mut().push(text.to_string()));
            copy_text(cx, "on the page");
        });
        assert_eq!(*copied.borrow(), ["on the page"]);
        // GPUI's wasn't called.
        assert_eq!(clipboard(cx).as_deref(), Some("natively"));
    }
}

//! Untrusted pages in Android web views, each over the part of the window it is given (android/src/…/Pages.kt).
//!
//! A web view is above everything Rune draws, so whoever shows one hides it when something of the app's comes over it.

use crate::{Event, WEB, send};

#[derive(Debug, PartialEq, Eq)]
pub enum Told {
    /// What the page's script posted, as it sent it.
    Message(i64, String),
    /// The page's process died, and its view with it.
    Gone(i64),
    /// The activity is a new one and every view is gone.
    Reset,
}

/// Whether there are web views here at all.
pub fn available() -> bool {
    cfg!(target_os = "android")
}

/// Shows `html` in page `id`'s view, making it if need be. It stays hidden until [`show`].
pub fn load(id: i64, title: &str, html: &str) {
    send("web.load", id, html);
    send("web.title", id, title);
}

/// Puts page `id` over `[x, y, w, h]` of the window, in points, and hides the others.
pub fn show(id: i64, [x, y, w, h]: [f32; 4]) {
    send("web.show", id, &format!("{x} {y} {w} {h}"));
}

pub fn hide() {
    send("web.hide", 0, "");
}

/// Runs a script in page `id`.
pub fn run(id: i64, script: &str) {
    send("web.run", id, script);
}

pub fn close(id: i64) {
    send("web.close", id, "");
}

/// What pages have said since the last call.
pub fn told() -> Vec<Told> {
    let read = |Event { what, id, text }| match what.as_str() {
        "web.message" => Some(Told::Message(id, text)),
        "web.gone" => Some(Told::Gone(id)),
        "web.reset" => Some(Told::Reset),
        _ => None,
    };
    WEB.take().into_iter().filter_map(read).collect()
}

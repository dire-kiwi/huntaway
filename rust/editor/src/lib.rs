//! Huntaway's text input in GPUI (HE-141, G1.2 of docs/plan/rust/04-milestones.md), and the base of the code editor that
//! replaces Monaco (G4.3). Zed's `editor`, `text` and `rope` crates are GPL-3.0 and not used: the text is a
//! [`ropey::Rope`] ([`buffer`]), and the views are ours over GPUI's `EntityInputHandler`, as GPUI's `input` example.
//!
//! - [`TextInput`]: a single-line field; [`TextArea::new`] makes a multi-line one that grows with its text.
//! - Caret and selection by keys and mouse (double-click a word, triple-click a line, drag), clipboard, undo and redo
//!   (a run of typing at once), the input method's composition, placeholder, disabled and read-only, password dots,
//!   a maximum length, soft wrap, scrolling to the caret, the React inputs' looks ([`InputStyle`]).
//! - Enter, its modified forms and Escape as the owner chooses ([`Keys`]), told with [`InputEvent`].
//! - A completion list at the caret with the owner's items ([`completion`]).
//! - G4.3: the code editor in place of Monaco ([`code::CodeEditor`]) and a language server client over the host's
//!   socket ([`lsp::LspClient`]).
//!
//! Call [`bind_keys`] (and [`code::bind_code_keys`]) once at start.

pub mod buffer;
pub mod code;
pub mod completion;
mod element;
pub mod gallery;
mod input;
pub mod lsp;
mod marks;
pub mod style;
#[cfg(test)]
mod tests;

pub use buffer::{Buffer, EditKind, Selection};
pub use completion::{CompletionItem, CompletionSource, Completions};
pub use input::*;
pub use marks::marks_a11y;
pub use style::InputStyle;

use gpui::{App, KeyBinding, OperatingSystem};

/// The key context the bindings are in.
pub const CONTEXT: &str = "TextInput";

thread_local! {
    static STILL_CARET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Carets stand still rather than blink (the web build's, where the system reduces motion): each blink draws the
/// whole window again.
pub fn set_still_caret(still: bool) {
    STILL_CARET.with(|c| c.set(still));
}

pub(crate) fn still_caret() -> bool {
    STILL_CARET.with(std::cell::Cell::get)
}

/// Binds the keys of [`TextInput`] in its key context, as a browser's text fields have them on this platform (on a
/// Mac, Cmd and Alt where others have Ctrl).
pub fn bind_keys(cx: &mut App) {
    let mut keys = keys_in(cx, CONTEXT);
    keys.push(KeyBinding::new("shift-tab", ShiftTab, Some(CONTEXT)));
    cx.bind_keys(keys);
}

/// A text field's bindings (motions, edits, clipboard, undo, the Enter keys) in the key context `context`: the code
/// editor's ([`code::bind_code_keys`]) start from them.
pub(crate) fn keys_in(cx: &App, context: &'static str) -> Vec<KeyBinding> {
    let mac = matches!(
        cx.platform_info().os,
        OperatingSystem::Mac | OperatingSystem::Ios
    );
    let c = Some(context);
    let mut keys = vec![
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("shift-backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new("shift-home", SelectHome, c),
        KeyBinding::new("shift-end", SelectEnd, c),
        KeyBinding::new("enter", Enter, c),
        KeyBinding::new("shift-enter", ShiftEnter, c),
        KeyBinding::new("alt-enter", AltEnter, c),
        KeyBinding::new("escape", Escape, c),
        KeyBinding::new("tab", Tab, c),
    ];
    if mac {
        keys.extend([
            KeyBinding::new("alt-backspace", DeleteWordLeft, c),
            KeyBinding::new("alt-delete", DeleteWordRight, c),
            KeyBinding::new("cmd-backspace", DeleteToLineStart, c),
            KeyBinding::new("alt-left", WordLeft, c),
            KeyBinding::new("alt-right", WordRight, c),
            KeyBinding::new("alt-shift-left", SelectWordLeft, c),
            KeyBinding::new("alt-shift-right", SelectWordRight, c),
            KeyBinding::new("cmd-left", Home, c),
            KeyBinding::new("cmd-right", End, c),
            KeyBinding::new("cmd-shift-left", SelectHome, c),
            KeyBinding::new("cmd-shift-right", SelectEnd, c),
            KeyBinding::new("cmd-up", DocStart, c),
            KeyBinding::new("cmd-down", DocEnd, c),
            KeyBinding::new("cmd-shift-up", SelectDocStart, c),
            KeyBinding::new("cmd-shift-down", SelectDocEnd, c),
            KeyBinding::new("cmd-a", SelectAll, c),
            KeyBinding::new("cmd-c", Copy, c),
            KeyBinding::new("cmd-x", Cut, c),
            KeyBinding::new("cmd-z", Undo, c),
            KeyBinding::new("cmd-shift-z", Redo, c),
            KeyBinding::new("cmd-enter", SecondaryEnter, c),
            KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, c),
        ]);
        #[cfg(not(target_family = "wasm"))]
        keys.push(KeyBinding::new("cmd-v", Paste, c));
    } else {
        keys.extend([
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, c),
            KeyBinding::new("ctrl-delete", DeleteWordRight, c),
            KeyBinding::new("ctrl-left", WordLeft, c),
            KeyBinding::new("ctrl-right", WordRight, c),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
            KeyBinding::new("ctrl-home", DocStart, c),
            KeyBinding::new("ctrl-end", DocEnd, c),
            KeyBinding::new("ctrl-shift-home", SelectDocStart, c),
            KeyBinding::new("ctrl-shift-end", SelectDocEnd, c),
            KeyBinding::new("ctrl-a", SelectAll, c),
            KeyBinding::new("ctrl-c", Copy, c),
            KeyBinding::new("ctrl-insert", Copy, c),
            KeyBinding::new("ctrl-x", Cut, c),
            KeyBinding::new("shift-delete", Cut, c),
            KeyBinding::new("ctrl-z", Undo, c),
            KeyBinding::new("ctrl-shift-z", Redo, c),
            KeyBinding::new("ctrl-y", Redo, c),
            KeyBinding::new("ctrl-enter", SecondaryEnter, c),
        ]);
        // On the web, Ctrl+V is left to the browser: its paste event is the only way a page reads the clipboard at
        // once, and gpui_web hands it to the focused input (EntityInputHandler::paste).
        #[cfg(not(target_family = "wasm"))]
        keys.extend([
            KeyBinding::new("ctrl-v", Paste, c),
            KeyBinding::new("shift-insert", Paste, c),
        ]);
    }
    keys
}

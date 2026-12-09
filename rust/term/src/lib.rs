//! huntaway-term: the terminal view that replaces xterm.js (docs/plan/rust/02-ui.md, The terminal). `alacritty_terminal`
//! doesn't build for wasm32-unknown-unknown (its event loop needs `polling`), so the emulator is ours on vte's parser
//! and its `Handler` ([`term`]), with xterm.js's colours ([`colors`]) and its encodings of keys and the mouse
//! ([`input`]). With the `view` feature, [`view::TerminalView`] draws it in GPUI and takes the keyboard and mouse.

pub mod colors;
pub mod input;
pub mod term;
#[cfg(feature = "view")]
pub mod view;

pub use term::Term;

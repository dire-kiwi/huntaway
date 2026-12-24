//! Interactive replies: the A2UI Express an agent writes between `<a2ui>` and `</a2ui>` lines, read and kept as surfaces
//! with their data, which an app draws in its own look. It is `packages/a2ui` and what that uses of A2UI, in Rust, and
//! draws nothing itself: the desktop app draws what it gives, and a server checks replies and teaches the rules with it.
//!
//! `fixtures` holds what the TypeScript makes of a set of cases, which the tests here compare with (README.md).

pub mod catalog;
mod compile;
mod expression;
mod functions;
mod macros;
pub mod message;
mod surface;
mod syntax;
mod thread;
mod validate;
mod value;

pub use functions::openable;
pub use surface::{Component, Data, Surface};
pub use thread::{Checked, Entry, NOT_A_BLOCK, Shown, Surfaces, View, check};
pub use value::{Child, Event, Pressed, Problem, Scope, words};

/// The rules an agent is given (`a2ui_rules`).
pub fn rules() -> &'static str {
    include_str!("../data/rules.md")
}

#[cfg(test)]
mod tests;

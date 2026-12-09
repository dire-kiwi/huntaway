//! A2UI for the board (packages/a2ui): splitting a reply into Markdown and `<a2ui>` blocks and reading the message a
//! click sends ([`message`]), the board's catalogs ([`catalog`], [`board`]), the rules agents are given ([`rules`]),
//! and A2UI's macros and v1.0 builder, ported from A2UI's Python agent SDK by way of the TypeScript ([`macros`],
//! [`builder`]), A2UI Express (`@a2ui/agent`'s parser and compiler, and the part of `@a2ui/web_core`'s message
//! processor a block goes through: [`express`]), and a thread's surfaces and the check of a reply, what `a2ui_check`
//! answers ([`thread`]), and the functions a drawn surface formats its values with ([`functions`]). No I/O: it builds for wasm32 too.
//!
//! What the compiler and the processor know of the catalogs (their schema helper's answers, their Zod schemas, their
//! child references) is recorded from the TypeScript for the board's catalogs (`scripts/catalog-facts.mjs`), so Express
//! is read against those (the basic catalog, and the board's macros) and no others.

pub mod board;
pub mod builder;
pub mod catalog;
pub mod error;
pub mod express;
pub mod functions;
pub mod macros;
pub mod message;
pub mod rules;
pub mod thread;

pub use board::{BoardTransform, board_catalogs, board_expander, board_macros, board_transform};
pub use catalog::{BASIC_CATALOG_ID, Catalog, PROTOCOL_VERSION, basic_catalog, basic_component};
pub use error::A2uiError;
pub use message::{
    ACTION_FENCE, Action, Click, Clicks, Segment, action_message, action_of, clicks_of, close_of,
    has_block, segments,
};
pub use rules::{BOARD_RULES, FALLBACK_SURFACE, board_rules, error_text, surface_ids_of};
pub use thread::{BlockView, CheckResult, ThreadEntry, ThreadSurfaces, board_check, check};

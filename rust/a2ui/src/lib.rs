//! A2UI for the board (packages/a2ui): splitting a reply into Markdown and `<a2ui>` blocks and reading the message a
//! click sends ([`message`]), the board's catalogs ([`catalog`], [`board`]), the rules agents are given ([`rules`]),
//! and A2UI's macros and v1.0 builder, ported from A2UI's Python agent SDK by way of the TypeScript ([`macros`],
//! [`builder`]). No I/O: it builds for wasm32 too.
//!
//! Not here: parsing a block's Express into A2UI messages, and drawing or checking them (`@a2ui/agent`'s Express
//! parser and `@a2ui/web_core`'s message processor, which `check.ts` and `thread.ts` run); see
//! docs/plan/rust/05-risks-and-open.md.

pub mod board;
pub mod builder;
pub mod catalog;
pub mod error;
pub mod macros;
pub mod message;
pub mod rules;

pub use board::{BoardTransform, board_catalogs, board_expander, board_macros, board_transform};
pub use catalog::{BASIC_CATALOG_ID, Catalog, PROTOCOL_VERSION, basic_catalog, basic_component};
pub use error::A2uiError;
pub use message::{
    ACTION_FENCE, Action, Click, Clicks, Segment, action_message, action_of, clicks_of, close_of,
    has_block, segments,
};
pub use rules::{BOARD_RULES, FALLBACK_SURFACE, board_rules, error_text, surface_ids_of};

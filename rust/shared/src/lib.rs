//! packages/shared in Rust (HE-141): plain functions with no I/O, used by the hooks, the server and the UI. Each module
//! is the TypeScript module of the same name (`approvalRules.ts` is `approval_rules`), which is its specification.
//!
//! Where the TypeScript works in UTF-16 (indexes, offsets, lengths), these work in UTF-8 byte offsets, said at each
//! function; lengths that limit something (a name's 200, a line's 1000) are counted in UTF-16 code units as the
//! TypeScript counts them. JavaScript's whitespace (`\s`, `trim`) is matched exactly (see `js`).

pub mod acp;
pub mod approval_rules;
pub mod board_tools;
pub mod browser_url;
pub mod frame_csp;
pub mod gh;
pub mod gh_targets;
pub mod html_render;
pub mod images;
pub mod keys;
pub mod output_styles;
pub mod pane_parts;
pub mod shell;
pub mod symbols;

mod js;

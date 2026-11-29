//! Huntaway's assistant area (docs/plan/rust/01-crates.md: docs · assistant · lsp · learning), above the runs and
//! below the MCP servers.
//!
//! - [`learning`]: learning subjects, their threads, record, rule and question cards, and their guides (HE-125,
//!   docs/plan/16-learning.md; R7.6).
//! - [`lsp`]: the language servers the guides' editors talk to over a socket (HE-137; R7.6).

pub mod js;
pub mod learning;
pub mod lsp;

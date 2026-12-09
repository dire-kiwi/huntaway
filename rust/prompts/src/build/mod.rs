//! The builders (apps/server/src/agents/prompts/): pure functions over a plain [`context::PromptContext`] that put the
//! pieces of [`crate::texts`] together.

pub mod context;
pub mod mentions;
pub mod project;
pub mod start;
pub mod system;

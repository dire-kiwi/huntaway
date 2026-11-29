//! Every piece of text the board gives an agent, byte for byte the TypeScript server's (apps/server/src/prompts/ in
//! [`texts`], the builders of apps/server/src/agents/prompts/ in [`build`]). No I/O and no services: what the
//! TypeScript `Prompts` service gathers (agents/Prompts.ts) is for the agents' crate to gather into a
//! [`build::context::PromptContext`].
//!
//! `tests/golden.rs` holds it to the TypeScript: `scripts/fixtures.mjs` runs the TypeScript functions over a set of
//! inputs and writes what they give to `tests/fixtures/`, and each case must come out the same here.

pub mod build;
pub mod js;
pub mod texts;
pub mod tools;

//! Every piece of text the board gives an agent, byte for byte the TypeScript server's (apps/server/src/prompts/ in
//! [`texts`], the builders of apps/server/src/agents/prompts/ in [`build`]). No I/O and no services: what the
//! TypeScript `Prompts` service gathers (agents/Prompts.ts) is for the agents' crate to gather into a
//! [`build::context::PromptContext`].
//!
//! `tests/golden.rs` holds it to the TypeScript: `scripts/fixtures.mjs` runs the TypeScript functions over a set of
//! inputs and writes what they give to `tests/fixtures/`, and each case must come out the same here.

//! Also here: the MCP servers' `initialize` instructions ([`texts::server_info`]), the side calls' inputs (the title
//! refresh, the stack title, the window prompt: [`texts::side_calls`]), and every built-in server's tools as
//! `tools/list` shows them ([`tools`], recorded from the TypeScript tool definitions).
//!
//! Not here, as docs/plan/07-agents.md leaves them with their areas (they are built from those areas' own state):
//! the `Prompts` service (agents/Prompts.ts, which gathers a `PromptContext`; its tests are service tests), the stack
//! facts it reads (agents/prompts/stack.ts `stackLevelOf`/`stackBriefOf`, over `tasks/lanes.ts`: they fill
//! [`texts::stack::stack_brief`] and [`texts::code_task::StackLevel`]), reading a title model's reply
//! (titles/text.ts `clean`, `isKeep`, `newTitle`, `worthAsking`; stackTitles/text.ts `parseStackReply`), the
//! permission prompts' and approval hook's texts (permissions/prompts.ts), the assistant's brief, check-in,
//! connection, Google and memory-workspace texts (assistant/), the routines' reports (automations/), the background
//! work's bookkeeping (runs/BackgroundWork.ts; its note is [`texts::common::lost_background`]), and the board tools'
//! results.

pub mod build;
pub mod js;
pub mod texts;
pub mod tools;

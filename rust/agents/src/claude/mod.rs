//! Claude Code (apps/server/src/agents/claude): how a run is launched ([`launch`], [`access`]), the stream-json lines
//! it writes ([`lines`]), and what they make of the thread ([`translate`], with [`state`], [`tools`], [`subagents`]
//! and [`requests`]). All pure: `huntaway-runs`' Claude output handler applies what they say.

pub mod access;
pub mod launch;
pub mod lines;
pub mod requests;
pub mod state;
pub mod subagents;
pub mod tools;
pub mod translate;

pub use lines::{ClaudeLine, LineProblem, decode_line};
pub use requests::{Prompt, PromptRequest, request_for_prompt};
pub use state::{TranslateWarning, TranslatorState};
pub use translate::{
    LineContext, LineEffect, Translated, TurnFacts, observe, state_from_items, translate,
};

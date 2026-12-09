//! A project's own instructions for the prompts the board sends as a task moves across it, or the defaults
//! (agents/prompts/project.ts).

use crate::js;
use crate::texts::common::{DEFAULT_MERGE, DEFAULT_REVIEW, DEFAULT_START};

/// `own`, trimmed, unless it is blank: then `fallback`.
fn own_or(own: Option<&str>, fallback: &str) -> String {
    js::trimmed(own).unwrap_or(fallback).to_string()
}

/// What a task's agent is told to do when it starts, from its project's `start_prompt` (None: no project, or none set).
pub fn project_start(start_prompt: Option<&str>) -> String {
    own_or(start_prompt, DEFAULT_START)
}

/// What the reviewer looks for, from its project's `review_prompt`.
pub fn project_review(review_prompt: Option<&str>) -> String {
    own_or(review_prompt, DEFAULT_REVIEW)
}

/// What a reviewer looks for: its own instructions (`own`) if it has some, else the project's.
pub fn reviewer_instructions(review_prompt: Option<&str>, own: Option<&str>) -> String {
    own_or(own, &project_review(review_prompt))
}

/// How the agent merges, from its project's `merge_prompt`.
pub fn project_merge(merge_prompt: Option<&str>) -> String {
    own_or(merge_prompt, DEFAULT_MERGE)
}

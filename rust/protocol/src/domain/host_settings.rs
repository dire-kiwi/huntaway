//! A host's agent defaults and settings (packages/contracts/src/host.ts, `HostSettings`).

pub use crate::contracts::host::*;

/// The efforts a host, profile or reviewer default may be (`HostEffort`).
pub const HOST_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The experiments this build knows (contracts' experiments.ts), in its order; each is on when the setting
/// `experiment_<id>` is `true`.
pub const EXPERIMENTS: [&str; 7] = [
    "fold_turns",
    "draft_cards",
    "check_ins",
    "a2ui",
    "code_mode",
    "claude_chrome",
    "learning",
];

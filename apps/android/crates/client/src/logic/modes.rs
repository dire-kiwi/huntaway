//! What an agent may do without asking (`PERMISSION_MODES` in packages/client).

/// Each mode, its name and what it means.
pub const MODES: [(&str, &str, &str); 6] = [
    ("default", "Ask", "Approve each tool call in the thread"),
    ("acceptEdits", "Accept edits", "Approve file edits automatically, ask for the rest"),
    ("auto", "Auto", "Claude's classifier approves routine actions and blocks risky ones"),
    ("plan", "Plan", "Explore read-only and propose a plan for approval first"),
    ("dontAsk", "Don't ask", "Never prompt; deny anything not already allowed"),
    ("bypassPermissions", "Bypass", "Approve everything without asking"),
];

pub fn mode_label(mode: &str) -> &str {
    MODES.iter().find(|m| m.0 == mode).map_or(mode, |m| m.1)
}

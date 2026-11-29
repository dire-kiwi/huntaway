//! AgentIcon.tsx: which agent a task runs with, as its maker's mark: Claude's (in its orange) for Claude Code,
//! Codex's for Codex, and a sparkle of the board's own for an ACP agent; the two last in the text's colour.

use gpui::{Div, Hsla, IntoElement, SharedString, Svg, div, prelude::*};

use crate::{asset_icon, theme};

/// An agent (`Agent` in the contract).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Acp,
}

impl Agent {
    /// The contract's name; anything else is Claude Code.
    pub fn parse(name: &str) -> Self {
        match name {
            "codex" => Agent::Codex,
            "acp" => Agent::Acp,
            _ => Agent::Claude,
        }
    }

    /// `agentInfo(agent).label`.
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Acp => "ACP agent (Antigravity)",
        }
    }
}

/// An agent's mark at `size` px; `color` is the text's, for the marks drawn in it (`AgentMark`).
pub fn agent_mark(agent: Agent, size: f32, color: impl Into<Hsla>) -> Svg {
    match agent {
        Agent::Claude => asset_icon("icons/agent-claude.svg", size, theme::claude()),
        Agent::Codex => asset_icon("icons/agent-codex.svg", size, color),
        Agent::Acp => asset_icon("icons/agent-acp.svg", size, color),
    }
}

/// The mark of the agent a task runs with, in the muted colour, named "<agent>: <model>" (`AgentIcon`).
pub fn agent_icon(agent: Agent, model: &str, size: f32) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(format!("agent-{model}")))
        .flex()
        .flex_none()
        .items_center()
        .text_color(theme::muted())
        .role(gpui::Role::Image)
        .aria_label(SharedString::from(format!("{}: {model}", agent.label())))
        .child(agent_mark(agent, size, theme::muted()))
}

/// GitHub's mark (settings/GithubRepos.tsx), in `color`.
pub fn github_mark(size: f32, color: impl Into<Hsla>) -> impl IntoElement {
    asset_icon("icons/github.svg", size, color)
}

/// Asana's mark (task/ExternalLinks.tsx), in its own coral.
pub fn asana_mark(size: f32) -> impl IntoElement {
    asset_icon("icons/asana.svg", size, gpui::rgb(0xf06a6a))
}

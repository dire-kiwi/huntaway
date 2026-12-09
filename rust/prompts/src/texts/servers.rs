//! The MCP servers' names, as the prompts name them (servers.ts).

/// The board's own tools.
pub const BOARD_SERVER: &str = "huntaway";
/// GitHub through the gh CLI.
pub const GH_SERVER: &str = "gh";
/// The profile's published documents.
pub const DOCS_SERVER: &str = "docs";
/// Computer use.
pub const DESKTOP_SERVER: &str = "desktop";
/// This host's Spaces, Linux desktops in Docker (HE-37).
pub const SPACES_SERVER: &str = "spaces";
/// Each task's own web browser (HE-62).
pub const BROWSER_SERVER: &str = "browser";

/// A tool of server `n` as a run names it: `` `n.x` `` on Codex, `mcp__n__x` on Claude Code.
pub(crate) fn tool(codex: bool, n: &str, x: &str) -> String {
    if codex {
        format!("`{n}.{x}`")
    } else {
        format!("mcp__{n}__{x}")
    }
}

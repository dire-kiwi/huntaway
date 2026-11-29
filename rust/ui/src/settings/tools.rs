//! Settings → Skills and MCP (agentTools/GlobalAgentToolsPanel.tsx).

use gpui::{AnyElement, Context, IntoElement, ParentElement, Window, div};
use huntaway_client::board::Board;

use super::SettingsPage;
use super::parts::panel_heading;

impl SettingsPage {
    pub(super) fn render_tools(
        &mut self,
        _board: &Board,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .child(panel_heading("Skills and MCP", None, None, false, vec![]))
            .into_any_element()
    }
}

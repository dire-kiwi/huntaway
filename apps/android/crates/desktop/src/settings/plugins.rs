//! What this host's plugins add to the board (`PluginsPanel` of apps/web/src/components/settings/panels.tsx).

use rune::{El, Tx, row, text};
use serde_json::Value;

use super::{Heading, faint, panel as page};
use crate::plugins::Plugin;
use crate::reads::Got;
use crate::state::State;
use crate::theme::{self, type_};
use crate::ui::{self, Kind, Look};
use crate::{form, icons};

fn card(s: &State, p: &Plugin) -> El {
    let name = row()
        .gap(8.0)
        .items_center()
        .child(text(p.name.clone()).font(type_::NAV).color(theme::fg()))
        .child(text(format!("{} {}", p.id, p.version)).font(type_::FAINT).color(theme::faint()));
    let tools = p.mcp.as_ref().map(|mcp| {
        let tools = if mcp.tools.is_empty() { String::new() } else { format!(": {}", mcp.tools.join(", ")) };
        faint(format!("Agents get its MCP server, mcp__{}{tools}.", p.id)).key("mcp")
    });
    let error = p.error.as_ref().map(|why| ui::error_text(&format!("It isn't running: {why}")).key("error"));
    let url = format!("{}/settings/plugins", s.link.url.trim_end_matches('/'));
    let own = p.settings.as_ref().filter(|_| p.error.is_none()).map(|_| {
        // Its settings are a page of its own HTML, which Rune doesn't draw.
        let look = Look { icon: Some(&icons::EXTERNAL_LINK), ..Look::default() };
        row().key("settings").child(ui::button(format!("plugins/{}/settings", p.id), "Its settings, in the browser", Kind::Secondary, look).on_press(
            move |s: &mut State, tx: &mut Tx| {
                if let Err(why) = tx.open_url(&url) {
                    s.say(format!("Couldn't open {url}: {why}"));
                }
            },
        ))
    });
    form::section(&format!("plugin/{}", p.id))
        .gap(6.0)
        .child(name)
        .children(p.description.clone().map(|d| faint(d).key("about")))
        .children(tools)
        .children(error)
        .children(own)
}

pub fn panel(s: &State) -> El {
    let host = s.board.local_host_id.clone().unwrap_or_default();
    let body = match s.read_as::<Vec<Plugin>>(&host, "plugins.list", Value::Null, None) {
        Got::Asking => vec![ui::spinner(14.0, theme::faint())],
        Got::Refused(why) => vec![ui::error_text(&why)],
        Got::Is(all) if all.is_empty() => vec![faint("This host runs no plugins.")],
        Got::Is(all) => all.iter().map(|p| card(s, p)).collect(),
    };
    let heading = Heading {
        title: "Plugins",
        about: "What this host's plugins add to the board.".into(),
        help: Some(
            "A plugin can add a page to the sidebar, an MCP server for agents, and a section of settings of its own. A project turns a plugin's MCP server off in its Skills and MCP settings.",
        ),
        ..Heading::default()
    };
    page(heading, body)
}

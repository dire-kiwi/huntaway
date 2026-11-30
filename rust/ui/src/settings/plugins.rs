//! Settings → Plugins (Plugins.tsx): the plugins this page's host runs (`plugins.list`), what each adds (its MCP
//! server's tools), and why one isn't running. A plugin's own section of settings is a page of its own in a frame
//! (plugins/PluginFrame.tsx, G5.5: `crate::plugins`), as tall as its page.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::Value;

use super::SettingsPage;
use super::parts::{Rich, card, help_text, panel_heading};

impl SettingsPage {
    pub(super) fn render_plugins(
        &mut self,
        board: &Board,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plugins: Vec<Value> = board
            .local_host_id
            .clone()
            .and_then(|h| {
                self.query(&h, "plugins.list", Value::Null, QueryOptions::default(), cx)
                    .value
                    .and_then(Result::ok)
            })
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let muted = theme::muted();
        let host = board.local_host_id.clone();
        // Each running plugin's section of settings: its page, read while it shows.
        let sections: Vec<Option<AnyElement>> = plugins
            .iter()
            .map(|p| {
                let host = host.clone()?;
                if !p["error"].is_null() || !p["settings"].is_object() {
                    return None;
                }
                let id = p["id"].as_str().unwrap_or_default().to_owned();
                if !crate::plugins::available(cx) {
                    return Some(crate::plugins::no_frames(12.5));
                }
                let payload = serde_json::json!({
                    "plugin": id, "slot": "settings", "path": "", "query": {}, "task_id": null,
                });
                let page = self.query(&host, "plugins.page", payload, QueryOptions::default(), cx);
                let el = match page.value {
                    None => huntaway_widgets::loading::spinner(13., theme::fg()),
                    Some(Err(e)) => huntaway_widgets::modal::error_box(
                        crate::task::model::error_text(&e).unwrap_or_default(),
                    )
                    .into_any_element(),
                    Some(Ok(page)) if page["type"] != "html" || page["empty"] == true => {
                        div().into_any_element()
                    }
                    Some(Ok(page)) => {
                        let context = crate::plugins::FrameContext {
                            host: host.clone(),
                            plugin: id.clone(),
                            slot: "settings",
                            path: String::new(),
                            task_id: None,
                        };
                        let title = page["title"].as_str().unwrap_or(&id).to_owned();
                        let html = page["html"].as_str().unwrap_or_default();
                        self.plugin_frames.frame(
                            format!("settings/{host}/{id}"),
                            context,
                            html,
                            &title,
                            false,
                            cx,
                        )
                    }
                };
                Some(div().pt(px(4.)).child(el).into_any_element())
            })
            .collect();
        div()
            .child(panel_heading(
                "Plugins",
                Some("What this host's plugins add to the board.".into()),
                Some(help_text(&[
                    "A plugin can add a page to the sidebar, an MCP server for agents, and a section of settings of \
                     its own, shown here. A project turns a plugin's MCP server off in its Skills and MCP settings.",
                ])),
                false,
                vec![],
            ))
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .when(plugins.is_empty(), |d| {
                        d.child(div().text_px(12.5).text_color(muted).child(huntaway_a11y::text("This host runs no plugins.")))
                    })
                    .children(plugins.iter().zip(sections).map(|(p, section)| {
                        let id = p["id"].as_str().unwrap_or_default();
                        let tools: Vec<&str> = p["mcp"]["tools"]
                            .as_array()
                            .map(|t| t.iter().filter_map(Value::as_str).collect())
                            .unwrap_or_default();
                        card()
                            .p(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .text_px(12.5)
                            .text_color(muted)
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_px(13.)
                                            .medium()
                                            .text_color(theme::fg())
                                            .child(p["name"].as_str().unwrap_or_default().to_string()),
                                    )
                                    .child(div().mono().text_px(11.5).text_color(theme::faint()).child(huntaway_a11y::text(format!(
                                        "{id} {}",
                                        p["version"].as_str().unwrap_or_default()
                                    )))),
                            )
                            .children(
                                p["description"]
                                    .as_str()
                                    .filter(|d| !d.is_empty())
                                    .map(|d| super::parts::Para::new(d.to_string(), muted, 12.5, 18.75)),
                            )
                            .when(p["mcp"].is_object(), |d| {
                                let mut r = Rich::new()
                                    .sans("Agents get its MCP server, ", muted)
                                    .mono(&format!("mcp__{id}"), muted);
                                if !tools.is_empty() {
                                    r = r.sans(&format!(": {}", tools.join(", ")), muted);
                                }
                                d.child(div().child(r.sans(".", muted).para(12.5, 18.75)))
                            })
                            .children(p["error"].as_str().map(|e| {
                                div().text_color(tw::red_400()).child(huntaway_a11y::text(format!("It isn't running: {e}")))
                            }))
                            .children(section)
                    })),
            )
            .into_any_element()
    }
}

use gpui::prelude::FluentBuilder as _;

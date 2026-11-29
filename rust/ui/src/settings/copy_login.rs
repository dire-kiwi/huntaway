//! Copy login (hosts/CopyLoginModal.tsx): a config's login and settings copied to another host that runs agents, into
//! its config of that name or a new one at the folder given, through the hub (`hub.hosts.copyConfig`, which exports the
//! archive on one host and imports it on the other). Session history and caches stay behind.

use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, WeakEntity,
    Window, div, prelude::*, px,
};
use huntaway_client::board::Board;
use huntaway_editor::{InputStyle, TextInput};
use huntaway_protocol::domain::{Agent, AgentConfig};
use huntaway_widgets::controls::{Button, Field, Toggle};
use huntaway_widgets::modal::{Modal, error_box, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::json;

use super::SettingsPage;
use super::configs::config_dir;
use super::parts::{Rich, can_run_agents};

pub struct CopyLoginForm {
    client: huntaway_client::Client,
    page: WeakEntity<SettingsPage>,
    from: AgentConfig,
    from_host: String,
    to: String,
    dir: Entity<TextInput>,
    overwrite: bool,
    busy: bool,
    error: Option<String>,
    done: Option<Vec<String>>,
}

/// The hosts a login can be copied to: connected ones that run agents, other than the config's own.
fn targets(board: &Board, from_host: &str) -> Vec<(String, String)> {
    board
        .hosts
        .iter()
        .filter(|h| can_run_agents(h) && h.id != from_host && h.connected)
        .map(|h| (h.id.clone(), h.name.clone()))
        .collect()
}

impl CopyLoginForm {
    pub fn new(
        client: huntaway_client::Client,
        page: WeakEntity<SettingsPage>,
        from: AgentConfig,
        from_host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().get();
        let to = targets(&board, &from_host)
            .first()
            .map(|t| t.0.clone())
            .unwrap_or_default();
        let dir_text = config_dir(&from);
        let dir = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            TextInput::new(window, cx)
                .with_style(style)
                .with_text(&dir_text)
        });
        cx.observe(&dir, |_, _, cx| cx.notify()).detach();
        // The folder's field comes once the page has the linked host: it follows the board.
        let board_changes = client.board().changes();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let mut changes = board_changes;
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
        CopyLoginForm {
            client,
            page,
            from,
            from_host,
            to,
            dir,
            overwrite: false,
            busy: false,
            error: None,
            done: None,
        }
    }

    fn close(&self, cx: &mut App) {
        let _ = self.page.update(cx, |p, cx| {
            p.dialog = None;
            cx.notify();
        });
    }

    fn submit(&mut self, existing: bool, cx: &mut Context<Self>) {
        if self.busy || self.to.is_empty() {
            return;
        }
        let Some(hub) = self.client.board().get().local_host_id.clone() else {
            self.error = Some("This board's own host isn't known yet.".into());
            cx.notify();
            return;
        };
        let mut payload = json!({
            "config": self.from.name,
            "from_host": self.from_host,
            "to_host": self.to,
            "overwrite": self.overwrite,
        });
        if !existing {
            payload["config_dir"] = self.dir.read(cx).text().into();
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&hub, "hub.hosts.copyConfig", payload).await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(v) => {
                        f.done = Some(
                            v["files"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|s| s.as_str().map(String::from))
                                .collect(),
                        )
                    }
                    Err(e) => f.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CopyLoginForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().get();
        let hosts = targets(&board, &self.from_host);
        if self.to.is_empty()
            && let Some(first) = hosts.first()
        {
            self.to = first.0.clone();
        }
        let codex = self.from.agent == Agent::Codex;
        let from_dir = config_dir(&self.from);
        let existing = board
            .claude_configs
            .iter()
            .find(|c| *c.host_id == *self.to && c.name == self.from.name)
            .map(|c| config_dir(c));
        let from_name = board
            .hosts
            .iter()
            .find(|h| h.id == self.from_host)
            .map_or("this host".to_string(), |h| h.name.clone());
        let this = cx.entity().downgrade();
        let title = format!("Copy \"{}\" login from {from_name}", self.from.name);
        let (close, cancel, submit) = (this.clone(), this.clone(), this.clone());
        let is_existing = existing.is_some();
        Modal::new("copy-login", title, move |_, cx| {
            let _ = close.update(cx, |f, cx| f.close(cx));
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .text_px(12.5)
                .child(
                    div().child(
                        Rich::new()
                            .sans(
                                if codex {
                                    "Copies the Codex login (auth.json), config.toml, AGENTS.md, skills, rules and prompts from "
                                } else {
                                    "Copies the Claude credentials, settings, skills, agents, commands and plugins from "
                                },
                                theme::muted(),
                            )
                            .mono(&from_dir, theme::muted())
                            .sans(". Session history and caches stay behind.", theme::muted())
                            .build(),
                    ),
                )
                .map(|d| {
                    if hosts.is_empty() {
                        d.child(div().text_color(theme::faint()).child(huntaway_a11y::text("No other host can take it.")))
                    } else {
                        let this = this.clone();
                        d.child(Field::new("To host").child(
                            Select::new(
                                "copy-to",
                                self.to.clone(),
                                hosts.iter().map(|(id, name)| SelectOption::new(id.clone(), name.clone())).collect(),
                            )
                            .map(super::parts::select_style)
                            .on_change(move |v, _, cx| {
                                let _ = this.update(cx, |f, cx| {
                                    f.to = v.to_string();
                                    cx.notify();
                                });
                            }),
                        ))
                    }
                })
                .map(|d| match &existing {
                    Some(dir) => {
                        let this = this.clone();
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(
                                    div().child(
                                        Rich::new()
                                            .sans(&format!("Into its existing \"{}\" config at ", self.from.name), theme::muted())
                                            .mono(dir, theme::muted())
                                            .sans(".", theme::muted())
                                            .build(),
                                    ),
                                )
                                .child(
                                    Toggle::new("copy-overwrite", self.overwrite, "Replace an existing login there").on_change(
                                        move |v, _, cx| {
                                            let _ = this.update(cx, |f, cx| {
                                                f.overwrite = v;
                                                cx.notify();
                                            });
                                        },
                                    ),
                                ),
                        )
                    }
                    None if !self.to.is_empty() => d.child(
                        Field::new("Config directory on that host")
                            .hint(huntaway_a11y::text(format!(
                                "A \"{}\" config is created there with this directory.",
                                self.from.name
                            )))
                            .child(self.dir.clone()),
                    ),
                    None => d,
                })
                .child(
                    modal_footer()
                        .gap(px(16.))
                        .children(self.error.clone().map(error_box))
                        .children(self.done.as_ref().map(|files| {
                            div()
                                .rounded(px(4.))
                                .bg(theme::alpha(tw::emerald_500(), 0.1))
                                .p(px(8.))
                                .text_color(tw::emerald_300())
                                .child(huntaway_a11y::text(format!("Copied {}.", files.join(", "))))
                        }))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    Button::new("copy-cancel")
                                        .ghost()
                                        .label(if self.done.is_some() { "Close" } else { "Cancel" })
                                        .on_click(move |_, _, cx| {
                                            let _ = cancel.update(cx, |f, cx| f.close(cx));
                                        }),
                                )
                                .when(self.done.is_none(), |d| {
                                    d.child(
                                        Button::new("copy-submit")
                                            .primary()
                                            .disabled(self.busy || self.to.is_empty())
                                            .label("Copy login")
                                            .on_click(move |_, _, cx| {
                                                let _ = submit.update(cx, |f, cx| f.submit(is_existing, cx));
                                            }),
                                    )
                                }),
                        ),
                ),
        )
    }
}

impl SettingsPage {
    /// Copy login's dialog for `from`, a config on `host`.
    pub(super) fn open_copy_login(
        &mut self,
        host: String,
        from: AgentConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (client, page) = (self.client.clone(), cx.entity().downgrade());
        let form = cx.new(|cx| CopyLoginForm::new(client, page, from, host, window, cx));
        self.dialog = Some(super::Dialog::CopyLogin(form));
        cx.notify();
    }
}

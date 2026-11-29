//! A new Space (HostSpaces.tsx' `NewSpaceModal`): its name, the host's Claude Code and Codex configs it's signed in
//! with (the first of each, or none), and Direct link; Create sends `spaces.create` and closes once it's taken.

use gpui::{
    App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_client::Client;
use huntaway_editor::{InputStyle, TextInput};
use huntaway_protocol::domain::Agent;
use huntaway_widgets::controls::{Button, Field, Toggle};
use huntaway_widgets::loading::spinner;
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::theme;
use serde_json::{Value, json};

use super::{Close, error_note, why};
use crate::settings::parts::select_style;

pub struct NewSpace {
    client: Client,
    host: String,
    name: Entity<TextInput>,
    /// The host's configs of each agent: (id, name).
    claudes: Vec<(String, String)>,
    codexes: Vec<(String, String)>,
    claude: String,
    codex: String,
    direct: bool,
    busy: bool,
    error: Option<String>,
    close: Close,
}

impl NewSpace {
    pub fn new(
        client: Client,
        host: String,
        close: Close,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let board = client.board().get();
        let of = |a: Agent| -> Vec<(String, String)> {
            board
                .claude_configs
                .iter()
                .filter(|c| *c.host_id == *host && c.agent == a)
                .map(|c| (c.id.to_string(), c.name.clone()))
                .collect()
        };
        let (claudes, codexes) = (of(Agent::Claude), of(Agent::Codex));
        let name = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_style(InputStyle::field())
                .with_placeholder("Browser tests".to_string())
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        name.update(cx, |i, cx| i.focus(window, cx));
        Self {
            claude: claudes.first().map(|c| c.0.clone()).unwrap_or_default(),
            codex: codexes.first().map(|c| c.0.clone()).unwrap_or_default(),
            client,
            host,
            name,
            claudes,
            codexes,
            direct: false,
            busy: false,
            error: None,
            close,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if name.is_empty() || self.busy {
            return;
        }
        let config = |id: &str| {
            if id.is_empty() {
                Value::Null
            } else {
                id.into()
            }
        };
        let payload = json!({
            "name": name,
            "claude_config_id": config(&self.claude),
            "codex_config_id": config(&self.codex),
            "direct": self.direct,
        });
        self.busy = true;
        self.error = None;
        cx.notify();
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, "spaces.create", payload).await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(_) => (f.close)(cx),
                    Err(e) => f.error = Some(why(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn picker(
    id: &'static str,
    value: &str,
    configs: &[(String, String)],
    this: gpui::WeakEntity<NewSpace>,
    set: fn(&mut NewSpace, String),
) -> impl IntoElement {
    let mut options = vec![SelectOption::new("", "Not signed in")];
    options.extend(
        configs
            .iter()
            .map(|(id, name)| SelectOption::new(id.clone(), name.clone())),
    );
    Select::new(id, value.to_string(), options)
        .map(select_style)
        .on_change(move |v: &SharedString, _, cx| {
            let _ = this.update(cx, |f, cx| {
                set(f, v.to_string());
                cx.notify();
            });
        })
}

impl Render for NewSpace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let ready = !self.name.read(cx).text().trim().is_empty() && !self.busy;
        let (close, cancel) = (self.close.clone(), self.close.clone());
        let (submit, create, direct) = (this.clone(), this.clone(), this.clone());
        Modal::new("new-space", "New Space", move |_, cx: &mut App| close(cx))
            .on_submit(move |_, cx| {
                let _ = submit.update(cx, |f, cx| f.submit(cx));
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(Field::new("Name").child(self.name.clone()))
                    .child(Field::new("Claude Code signed in as").child(picker(
                        "new-space-claude",
                        &self.claude,
                        &self.claudes,
                        this.clone(),
                        |f, v| f.claude = v,
                    )))
                    .child(Field::new("Codex signed in as").child(picker(
                        "new-space-codex",
                        &self.codex,
                        &self.codexes,
                        this.clone(),
                        |f, v| f.codex = v,
                    )))
                    .child(
                        Toggle::new(
                            "new-space-direct",
                            self.direct,
                            div().child(
                                huntaway_a11y::text("Direct link: reachable on this host's network, not only through the board"),
                            ),
                        )
                        .on_change(move |v, _, cx| {
                            let _ = direct.update(cx, |f, cx| {
                                f.direct = v;
                                cx.notify();
                            });
                        }),
                    )
                    .children(self.error.clone().map(error_note)),
            )
            .footer(
                modal_footer().child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            Button::new("new-space-cancel")
                                .ghost()
                                .label("Cancel")
                                .on_click(move |_, _, cx| cancel(cx)),
                        )
                        .child(
                            Button::new("new-space-create")
                                .disabled(!ready)
                                .when(self.busy, |b| b.child(spinner(12., theme::fg())))
                                .label("Create")
                                .on_click(move |_, _, cx| {
                                    let _ = create.update(cx, |f, cx| f.submit(cx));
                                }),
                        ),
                ),
                32.,
            )
    }
}

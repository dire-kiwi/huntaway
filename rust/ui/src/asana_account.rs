//! Connecting a profile to Asana (task/ExternalLinks.tsx's `ConnectAsana` and `AsanaAccount`, HE-141): its personal
//! access token, which the host checks with Asana and keeps (`profiles.update`'s `asana_token`). In the dialog that
//! finds an Asana task ([`crate::asana`]), and in the profile's form, which also takes it off.

use gpui::{
    AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled, Window,
    div, prelude::*, px,
};
use huntaway_client::Client;
use huntaway_editor::{EnterKey, InputEvent, InputStyle, Keys, TextInput};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw};
use serde_json::json;

use crate::settings::parts::Rich;

const ASANA_TOKENS_URL: &str = "https://app.asana.com/0/my-apps";

/// The profile was connected.
pub struct Connected;

/// `ConnectAsana`: what it's for, the token's field and Connect.
pub struct ConnectAsana {
    client: Client,
    host: String,
    profile_id: String,
    /// Asana turned the token down since it was saved.
    expired: bool,
    token: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
}

impl EventEmitter<Connected> for ConnectAsana {}

impl ConnectAsana {
    pub fn new(
        client: Client,
        host: String,
        profile_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Enter and Ctrl+Enter are its own: the form it's in doesn't take them.
        let keys = Keys {
            enter: EnterKey::Emit,
            shift_enter: EnterKey::Emit,
            secondary_enter: EnterKey::Emit,
            alt_enter: EnterKey::Emit,
            escape: EnterKey::Propagate,
        };
        let token = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_style(InputStyle::field())
                .with_password(true)
                .with_placeholder("Asana personal access token")
                .with_keys(keys)
        });
        cx.subscribe(&token, |v, _, e: &InputEvent, cx| match e {
            InputEvent::Submit(_) => v.connect(cx),
            InputEvent::Changed => cx.notify(),
            _ => {}
        })
        .detach();
        Self {
            client,
            host,
            profile_id,
            expired: false,
            token,
            busy: false,
            error: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.token.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Asks for a token again, for one Asana no longer accepts.
    pub fn expired(&mut self, cx: &mut Context<Self>) {
        self.expired = true;
        self.token.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        let token = self.token.read(cx).text().trim().to_owned();
        if token.is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let saving = self.client.mutate(
            &self.host,
            "profiles.update",
            json!({ "id": self.profile_id, "patch": { "asana_token": token } }),
        );
        cx.spawn(async move |this, cx| {
            let r = saving.await;
            this.update(cx, |v, cx| {
                v.busy = false;
                match r {
                    Ok(_) => {
                        v.expired = false;
                        cx.emit(Connected);
                    }
                    Err(e) => v.error = Some(crate::app::error_text(&e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for ConnectAsana {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.client.board().with(|b| {
            b.profiles
                .iter()
                .find(|p| *p.host_id == *self.host && p.id == self.profile_id)
                .map(|p| p.name.clone())
                .unwrap_or_default()
        });
        let empty = self.token.read(cx).text().trim().is_empty();
        let muted = theme::muted();
        let lead = if self.expired {
            "Asana no longer accepts this profile's token. Connect the "
        } else {
            "Connect the "
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                Rich::new()
                    .sans(lead, muted)
                    .sans(&name, theme::fg())
                    .sans(
                        " profile to Asana with a personal access token, which you can create in ",
                        muted,
                    )
                    .link("Asana's developer console", ASANA_TOKENS_URL)
                    .sans(
                        ". It's kept on this host, and used to find the tasks you link.",
                        muted,
                    )
                    .para(12.5, 12.5 * 1.625),
            )
            .child(self.token.clone())
            .children(self.error.clone().map(|e| {
                div()
                    .rounded(px(4.))
                    .bg(alpha(tw::red_500(), 0.1))
                    .p(px(8.))
                    .text_px(11.5)
                    .text_color(tw::red_300())
                    .child(huntaway_a11y::text(e))
            }))
            .child(
                div().flex().justify_end().child(
                    Button::new("asana-connect")
                        .primary()
                        .disabled(empty || self.busy)
                        .when(self.busy, |b| {
                            b.child(huntaway_widgets::loading::spinner(12., theme::fg()))
                        })
                        .label("Connect")
                        .on_click(cx.listener(|v, _, _, cx| v.connect(cx))),
                ),
            )
    }
}

/// `AsanaAccount`: who the profile is connected to Asana as, and Disconnect; else Connect…. Saved as it's changed, so it
/// follows the board rather than the form it's in.
pub struct AsanaAccount {
    client: Client,
    host: String,
    profile_id: String,
    connecting: Option<Entity<ConnectAsana>>,
    error: Option<String>,
}

impl AsanaAccount {
    pub fn new(client: Client, host: String, profile_id: String, cx: &mut Context<Self>) -> Self {
        let mut changes = client.board().changes();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while changes.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
        Self {
            client,
            host,
            profile_id,
            connecting: None,
            error: None,
        }
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (client, host, id) = (
            self.client.clone(),
            self.host.clone(),
            self.profile_id.clone(),
        );
        let form = cx.new(|cx| ConnectAsana::new(client, host, id, window, cx));
        form.update(cx, |f, cx| f.focus(window, cx));
        cx.subscribe(&form, |a, _, _: &Connected, cx| {
            a.connecting = None;
            cx.notify();
        })
        .detach();
        self.connecting = Some(form);
        cx.notify();
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        let saving = self.client.mutate(
            &self.host,
            "profiles.update",
            json!({ "id": self.profile_id, "patch": { "asana_token": null } }),
        );
        cx.spawn(async move |this, cx| {
            if let Err(e) = saving.await {
                this.update(cx, |a, cx| {
                    a.error = Some(crate::app::error_text(&e));
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for AsanaAccount {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let user = self.client.board().with(|b| {
            b.profiles
                .iter()
                .find(|p| *p.host_id == *self.host && p.id == self.profile_id)
                .and_then(|p| p.asana_user.clone())
        });
        let row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_px(12.5)
            .text_color(theme::muted());
        match (user, &self.connecting) {
            (Some(user), _) => row
                .child(huntaway_widgets::agent::asana_mark(12.))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(huntaway_a11y::text(format!("Connected as {user}"))),
                )
                .child(
                    IconButton::new("asana-disconnect", Icon::X, 13.)
                        .title("Disconnect from Asana")
                        .on_click(cx.listener(|a, _, _, cx| a.disconnect(cx))),
                )
                .children(self.error.clone().map(|e| {
                    div()
                        .text_color(tw::red_400())
                        .child(huntaway_a11y::text(e))
                }))
                .into_any_element(),
            (None, Some(form)) => form.clone().into_any_element(),
            (None, None) => row
                .child(huntaway_a11y::text("Not connected."))
                .child(
                    Button::new("asana-account-connect")
                        .small()
                        .label("Connect…")
                        .on_click(cx.listener(|a, _, window, cx| a.connect(window, cx))),
                )
                .into_any_element(),
        }
    }
}

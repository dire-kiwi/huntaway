//! Settings → Assistant (Assistants.tsx, task/GoogleCard.tsx): each profile's assistant's Google connection, on the
//! host its assistant runs on (`assistantHome`): whether its Google Workspace server is connected and as whom
//! (`assistant.google`), and if not, what's missing and how to set it up (`assistant.setupGoogle`).

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, IconButton};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::json;

use super::SettingsPage;
use super::parts::{Rich, card, dot, panel_heading};

/// Where a profile's assistant is (`assistantHome`): its host, its profile there, or why it can't be had.
#[derive(Clone, Debug, PartialEq)]
pub struct Home {
    pub host_id: String,
    pub profile_id: Option<String>,
    /// "offline" or "no_profile".
    pub unavailable: Option<&'static str>,
}

pub fn assistant_home(board: &Board, name: &str) -> Option<Home> {
    let local = board.hosts.iter().find(|h| h.local);
    let picked = board
        .profiles
        .iter()
        .find(|p| p.name == name && Some(&*p.host_id) == local.map(|h| h.id.as_str()))
        .and_then(|p| p.assistant_host.clone());
    if let Some(picked) = picked.filter(|p| Some(p.as_str()) != local.map(|h| h.id.as_str())) {
        let connected = board
            .hosts
            .iter()
            .find(|h| h.id == picked)
            .is_some_and(|h| h.connected);
        if !connected {
            return Some(Home {
                host_id: picked,
                profile_id: None,
                unavailable: Some("offline"),
            });
        }
        let there = board
            .profiles
            .iter()
            .find(|p| p.name == name && *p.host_id == *picked);
        return Some(Home {
            profile_id: there.map(|p| p.id.clone()),
            unavailable: there.is_none().then_some("no_profile"),
            host_id: picked,
        });
    }
    let homes: Vec<_> = board
        .profiles
        .iter()
        .filter_map(|p| {
            let h = board.hosts.iter().find(|h| *h.id == *p.host_id)?;
            (p.name == name && h.connected).then_some((p, h))
        })
        .collect();
    let (p, _) = homes.iter().find(|(_, h)| h.local).or(homes.first())?;
    Some(Home {
        host_id: p.host_id.to_string(),
        profile_id: Some(p.id.clone()),
        unavailable: None,
    })
}

/// Why a profile's assistant can't be opened on its host, as a sentence (`unavailableNote`).
pub fn unavailable_note(profile: &str, host: &str, why: &str) -> String {
    if why == "offline" {
        format!(
            "{profile}'s assistant runs on {host}, which is offline. It's there again once the host reconnects."
        )
    } else {
        format!(
            "{profile}'s assistant runs on {host}, which has no {profile} profile yet. Add one there in Settings → \
             Profiles."
        )
    }
}

/// A command to run, with a button that copies it.
fn command(id: &str, text: String) -> gpui::Div {
    let copy = text.clone();
    div()
        .mt(px(4.))
        .flex()
        .items_start()
        .gap(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::alpha(theme::bg(), 0.6))
        .px(px(8.))
        .py(px(4.))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .mono()
                .text_px(11.)
                .text_color(theme::alpha(theme::fg(), 0.9))
                .child(huntaway_a11y::text(text)),
        )
        .child(
            div().size(px(20.)).flex_none().child(
                IconButton::new(SharedString::from(format!("copy-{id}")), Icon::Copy, 11.)
                    .title("Copy")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()))
                    }),
            ),
        )
}

impl SettingsPage {
    pub(super) fn render_assistant(
        &mut self,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let names = huntaway_client::page::profile_names(board);
        if names.is_empty() {
            return div().into_any_element();
        }
        let cards: Vec<AnyElement> = names
            .iter()
            .filter_map(|name| {
                let home = assistant_home(board, name)?;
                let host = board.hosts.iter().find(|h| h.id == home.host_id).cloned();
                let local = board.hosts.iter().find(|h| h.local).cloned();
                let remote = host.as_ref().filter(|h| !h.local);
                let body: AnyElement = match (&home.unavailable, &home.profile_id) {
                    (None, Some(pid)) => div()
                        .child(
                            div()
                                .mb(px(8.))
                                .text_px(11.)
                                .semibold()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::A11yExt::a11y(
                                    "GOOGLE",
                                    huntaway_a11y::text_node("Google"),
                                )),
                        )
                        .child(self.google_card(&home.host_id, pid, window, cx))
                        .into_any_element(),
                    (why, _) => div()
                        .text_px(12.5)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(unavailable_note(
                            name,
                            host.as_ref().map_or("its host", |h| h.name.as_str()),
                            why.unwrap_or("no_profile"),
                        )))
                        .into_any_element(),
                };
                let board_name = local.as_ref().map_or("this board".to_string(), |h| h.name.clone());
                Some(
                    card()
                        .child(
                            div()
                                .border_b_1()
                                .border_color(theme::line())
                                .px(px(16.))
                                .py(px(10.))
                                .text_px(13.)
                                .child(
                                    Rich::new()
                                        .sans(name, theme::fg())
                                        .sans(
                                            &remote.map_or(String::new(), |h| format!(" · on {}", h.name)),
                                            theme::faint(),
                                        )
                                        .build(),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(20.))
                                .p(px(16.))
                                .children(remote.map(|h| {
                                    div().text_px(12.5).text_color(theme::muted()).child(huntaway_a11y::text(if h.uplink {
                                        format!(
                                            "Its agents can use {board_name}'s projects and tasks, with the access \
                                             their profile has here."
                                        )
                                    } else {
                                        format!(
                                            "Its agents can't use {board_name}'s projects and tasks. Let them in \
                                             Settings → Hosts ({}).",
                                            h.name
                                        )
                                    }))
                                }))
                                .child(body),
                        )
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Group)
                                .name(format!("{name}'s assistant")),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        div()
            .child(panel_heading(
                "Assistant",
                Some(
                    "What each profile's assistant reaches beyond the board: its Google account (Gmail, Calendar and \
                     Drive)."
                        .into(),
                ),
                None,
                false,
                vec![],
            ))
            .child(div().mt(px(20.)).flex().flex_col().gap(px(12.)).children(cards))
            .into_any_element()
    }

    /// The Google card of profile `profile_id`'s assistant on `host` (`GoogleCard`).
    fn google_card(
        &mut self,
        host: &str,
        profile_id: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let read = self.query(
            host,
            "assistant.google",
            json!({"profile_id": profile_id}),
            QueryOptions::default(),
            cx,
        );
        let key = format!("{host}:{profile_id}");
        let acted = self.local.google.get(&key).cloned();
        let action = self.action(&format!("google-{key}"));
        let busy = action
            .busy
            .then(|| self.local.voice_doing.clone())
            .flatten();
        let st = acted.clone().or(read.value.clone().and_then(Result::ok));
        let err = action.error.clone().or_else(|| {
            acted
                .is_none()
                .then(|| {
                    read.value
                        .clone()
                        .and_then(|r| r.err())
                        .map(|e| e.to_string())
                })
                .flatten()
        });
        let Some(st) = st else {
            return match err {
                Some(e) => div()
                    .text_px(12.)
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e))
                    .into_any_element(),
                None => huntaway_widgets::loading::spinner(14., theme::muted()).into_any_element(),
            };
        };
        let connected = st["connected"].as_bool() == Some(true);
        let server_missing =
            !st["server"].is_object() || st["server"]["on"].as_bool() != Some(true);
        let st_host = st["host"].as_str().unwrap_or_default().to_string();
        let this = cx.entity().downgrade();
        let act = |what: &'static str| {
            let (this, host, pid, key) = (
                this.clone(),
                host.to_string(),
                profile_id.to_string(),
                key.clone(),
            );
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let (method, payload) = if what == "setup" {
                    ("assistant.setupGoogle", json!({"profile_id": pid}))
                } else {
                    (
                        "assistant.google",
                        json!({"profile_id": pid, "check": true}),
                    )
                };
                let key2 = key.clone();
                let _ = this.update(cx, |p, cx| {
                    p.local.voice_doing = Some(what.to_string());
                    p.mutate(
                        &format!("google-{key}"),
                        &host,
                        method,
                        payload,
                        move |p, r, _| {
                            if let Ok(v) = r {
                                p.local.google.insert(key2, v);
                            }
                        },
                        cx,
                    )
                });
            }
        };
        let dot_color: gpui::Hsla = if connected {
            if st["verified"].as_bool() == Some(false) {
                tw::amber_400().into()
            } else {
                tw::emerald_400().into()
            }
        } else {
            theme::faint().into()
        };
        let open_how = self.local.google_how.contains(&key) != !server_missing;
        let toggle_how = {
            let (this, key) = (this.clone(), key.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    if !p.local.google_how.remove(&key) {
                        p.local.google_how.insert(key.clone());
                    }
                    cx.notify();
                });
            }
        };
        let secret = st["client_secret"]["path"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let port = st["consent_port"].as_i64().unwrap_or(0);
        let mut how = div()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::alpha(theme::line(), 0.7))
            .px(px(10.))
            .py(px(6.))
            .child(
                div()
                    .id(SharedString::from(format!("how-{key}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme::muted())
                    .hover(|s| s.text_color(theme::fg()))
                    .child(huntaway_widgets::asset_icon(
                        if open_how {
                            "icons/disclosure-open.svg"
                        } else {
                            "icons/disclosure-closed.svg"
                        },
                        8.,
                        theme::muted(),
                    ))
                    .child(huntaway_a11y::text("How to connect"))
                    .on_click(toggle_how),
            );
        if open_how {
            let step = |n: usize, children: Vec<AnyElement>| {
                div()
                    .flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .w(px(12.))
                            .flex_none()
                            .child(huntaway_a11y::text(format!("{n}."))),
                    )
                    .child(div().min_w_0().flex_1().children(children))
            };
            how = how.child(
                div()
                    .mt(px(6.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_color(theme::muted())
                    .child(step(1, vec![
                        div()
                            .child(
                                Rich::new()
                                    .sans("In Google Cloud, enable the Gmail, Calendar and Drive APIs and make an OAuth client of type ", theme::muted())
                                    .sans("Desktop app", theme::fg())
                                    .sans(". Download its JSON to ", theme::muted())
                                    .mono(&secret, theme::alpha(theme::fg(), 0.9))
                                    .sans(&format!(" on {st_host}, readable by you alone:"), theme::muted())
                                    .build(),
                            )
                            .into_any_element(),
                        command("chmod", format!("chmod 600 {secret}")).into_any_element(),
                    ]))
                    .child(step(2, vec![
                        div().child(huntaway_a11y::text("Forward the sign-in's port from this machine:")).into_any_element(),
                        command("ssh", format!("ssh -N -L {port}:127.0.0.1:{port} {st_host}")).into_any_element(),
                        div()
                            .child(huntaway_a11y::text(format!("then sign in on {st_host}, and open the link it prints here:")))
                            .into_any_element(),
                        command("consent", st["consent_command"].as_str().unwrap_or_default().to_string())
                            .into_any_element(),
                    ]))
                    .child(step(3, vec![
                        div()
                            .child(
                                Rich::new()
                                    .sans("Check again. ", theme::muted())
                                    .sans("An assistant host", theme::accent())
                                    .sans(" in the guide has the details.", theme::muted())
                                    .build(),
                            )
                            .into_any_element(),
                    ])),
            );
        }
        let warnings: Vec<String> = st["warnings"]
            .as_array()
            .map(|w| {
                w.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_px(12.5)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(dot(8., dot_color))
                    .child(div().min_w_0().flex_1().truncate().text_color(theme::fg()).child(huntaway_a11y::text(if connected {
                        format!("Connected as {}", st["account"].as_str().unwrap_or("?"))
                    } else {
                        "Not connected".into()
                    })))
                    .child(
                        Button::new(SharedString::from(format!("google-check-{key}")))
                            .small()
                            .ghost()
                            .disabled(busy.is_some())
                            .title(if connected {
                                "Check with Google that its sign-in still works"
                            } else {
                                "Look again"
                            })
                            .when(busy.as_deref() == Some("check"), |b| {
                                b.child(huntaway_widgets::loading::spinner(12., theme::muted()))
                            })
                            .label(if connected { "Test" } else { "Check again" })
                            .on_click(act("check")),
                    ),
            )
            .child(super::parts::Para::new(
                format!(
                    "Gmail, Calendar and Drive for the assistant and its routines, through a Google Workspace MCP \
                     server on {st_host}. Project tasks don't get it."
                ),
                theme::muted(),
                12.5,
                18.75,
            ))
            .when(st["verified"].as_bool() == Some(true), |d| {
                d.child(div().text_color(tw::emerald_400()).child(huntaway_a11y::text("Google took its sign-in just now.")))
            })
            .children(st["verify_error"].as_str().map(|e| div().text_color(tw::amber_300()).child(huntaway_a11y::text(e.to_string()))))
            .children(st["problem"].as_str().map(|e| div().text_color(tw::amber_300()).child(huntaway_a11y::text(e.to_string()))))
            .children(
                warnings
                    .into_iter()
                    .map(|w| div().text_color(theme::alpha(tw::amber_300(), 0.9)).child(huntaway_a11y::text(w))),
            )
            .when(server_missing, |d| {
                d.child(
                    div().flex().child(
                        Button::new(SharedString::from(format!("google-setup-{key}")))
                            .small()
                            .disabled(busy.is_some())
                            .when(busy.as_deref() == Some("setup"), |b| {
                                b.child(huntaway_widgets::loading::spinner(12., theme::fg()))
                            })
                            .label(if st["server"].is_object() {
                                "Switch the Google server on"
                            } else {
                                "Add the Google server"
                            })
                            .on_click(act("setup")),
                    ),
                )
            })
            .when(!connected, |d| d.child(how))
            .children(err.map(|e| div().text_px(12.).text_color(tw::red_400()).child(huntaway_a11y::text(e))))
            .into_any_element()
    }
}

/// Settings → Assistant's Google card of one profile's assistant, on its own: a connection card's Set up dialog
/// (ConnectionCard.tsx's `GoogleCard` in a `Modal`). It draws the settings page's card, with its reads and actions.
pub struct GoogleSetup {
    page: gpui::Entity<SettingsPage>,
    host: String,
    profile_id: String,
    _observe: gpui::Subscription,
}

impl GoogleSetup {
    pub fn new(
        client: huntaway_client::Client,
        host: String,
        profile_id: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let page = cx.new(|cx| {
            SettingsPage::new(
                client,
                None,
                None,
                super::View::Settings {
                    tab: Some("assistant".into()),
                },
                cx,
            )
        });
        let observe = cx.observe(&page, |_, _, cx| cx.notify());
        Self {
            page,
            host,
            profile_id,
            _observe: observe,
        }
    }
}

impl gpui::Render for GoogleSetup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (host, profile) = (self.host.clone(), self.profile_id.clone());
        self.page
            .update(cx, |page, cx| page.google_card(&host, &profile, window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_client::board::HostItem;
    use std::sync::Arc;

    fn host(id: &str, local: bool, connected: bool) -> Arc<huntaway_protocol::host::Host> {
        Arc::new(
            serde_json::from_value(json!({
                "id": id, "name": id, "local": local, "connected": connected, "mode": if local { "local" } else { "outbound" },
                "agents": true, "url": null, "version": null, "protocol": null, "capabilities": [], "commit": null,
                "updates_from": null, "last_seen": null, "last_message_at": null, "uplink": false
            }))
            .unwrap(),
        )
    }

    fn profile(
        host: &str,
        id: &str,
        name: &str,
        assistant_host: Option<&str>,
    ) -> HostItem<huntaway_protocol::domain::Profile> {
        let p = json!({
            "id": id, "name": name, "claude_config_ids": [], "default_model": null, "agent_access": [],
            "github_account": null, "clone_dir": null, "asana_user": null, "asana_enabled": true, "limit_wait": false,
            "limit_switch": false, "reviewers": [], "summarizers": [], "merge_approval": false,
            "require_pr_approval": false, "assistant_host": assistant_host, "assistant_config_id": null,
            "threads_config_id": null, "telemetry": false, "telemetry_titles": false, "tint": null,
            "created_at": "2026-01-01T00:00:00.000Z"
        });
        HostItem {
            host_id: host.into(),
            item: Arc::new(serde_json::from_value(p).unwrap()),
        }
    }

    #[test]
    fn the_assistant_is_where_the_local_profile_says() {
        let mut board = Board {
            hosts: Arc::new(vec![
                host("a", true, true),
                host("b", false, true),
                host("c", false, false),
            ]),
            ..Default::default()
        };
        board.profiles = Arc::new(vec![
            profile("a", "pa", "Work", None),
            profile("b", "pb", "Work", None),
        ]);
        assert_eq!(
            assistant_home(&board, "Work"),
            Some(Home {
                host_id: "a".into(),
                profile_id: Some("pa".into()),
                unavailable: None
            })
        );
        board.profiles = Arc::new(vec![
            profile("a", "pa", "Work", Some("b")),
            profile("b", "pb", "Work", None),
        ]);
        assert_eq!(
            assistant_home(&board, "Work")
                .unwrap()
                .profile_id
                .as_deref(),
            Some("pb")
        );
        board.profiles = Arc::new(vec![profile("a", "pa", "Work", Some("c"))]);
        assert_eq!(
            assistant_home(&board, "Work").unwrap().unavailable,
            Some("offline")
        );
        board.profiles = Arc::new(vec![profile("a", "pa", "Work", Some("b"))]);
        assert_eq!(
            assistant_home(&board, "Work").unwrap().unavailable,
            Some("no_profile")
        );
        assert_eq!(assistant_home(&board, "Home"), None);
    }
}

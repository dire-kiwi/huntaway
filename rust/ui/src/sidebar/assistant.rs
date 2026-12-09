//! The active profile's assistant, which opens full width (sidebar/AssistantEntry.tsx): on the host the profile names for
//! it, with why it can't be had there when it can't. None for a profile no host has one for.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::route::Route;
use huntaway_protocol::domain::Status;
use huntaway_widgets::status::running_dot;
use huntaway_widgets::theme::{self, tw};

use super::Sidebar;
use crate::assistant::{assistant_home, find_assistant, unavailable_note};
use crate::parts::{attention_badge, icon, nav_item_titled};

impl Sidebar {
    pub(super) fn assistant_entry(
        &self,
        profile: &str,
        route: &Route,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let board = &self.app.read(cx).board;
        let home = assistant_home(board, profile)?;
        let task = home
            .profile_id
            .as_deref()
            .and_then(|id| find_assistant(board, &home.host_id, id));
        let running = task.is_some_and(|t| t.running);
        let attention = task.is_some_and(|t| t.status == Status::NeedsAttention);
        let title = match home.unavailable {
            Some(why) => {
                let host = board.hosts.iter().find(|h| h.id == home.host_id);
                unavailable_note(profile, host.map_or("its host", |h| &h.name), why)
            }
            None => {
                format!("{profile}'s assistant: a lasting conversation, outside every project")
            }
        };
        let right = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .when_some(home.unavailable, |d, why| {
                let name = if why == "offline" {
                    "Offline"
                } else {
                    "Unavailable"
                };
                d.child(
                    div()
                        .size(px(6.))
                        .rounded_full()
                        .bg(tw::red_400())
                        .a11y(Node::new(Role::Generic).attr("aria-label", name)),
                )
            })
            .when(running, |d| d.child(running_dot()))
            .children(attention_badge(usize::from(attention)));
        let to = Route::Assistant {
            profile: profile.to_owned(),
        };
        let on = *route == to;
        Some(
            div()
                .child(huntaway_a11y::open(
                    Node::new(Role::Navigation).name("Assistant"),
                ))
                .px(px(8.))
                .pb(px(12.))
                .child(
                    nav_item_titled(
                        "assistant",
                        icon("bot", 15., theme::muted()),
                        "Assistant",
                        on,
                        false,
                        narrow,
                        Some(right.into_any_element()),
                        Some(title),
                        None,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| s.go(to.clone(), cx))),
                )
                .child(huntaway_a11y::close())
                .into_any_element(),
        )
    }
}

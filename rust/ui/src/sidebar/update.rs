//! The sidebar's Update button (settings/Server.tsx's `UpdateButton`): a restart under way, commits the server isn't
//! running, or a newer release downloaded and ready. It opens the restart dialog.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use huntaway_widgets::theme;

use super::Sidebar;
use crate::parts::icon;

impl Sidebar {
    /// The Update button's restart dialog, over this board's own server as its status is now.
    fn open_restart(&mut self, kind: crate::restart::Kind, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let (Some(client), Some(status), Some(host)) = (
            app.client.clone(),
            app.server_status.clone(),
            app.board.local_host_id.clone(),
        ) else {
            return;
        };
        let this = cx.entity().downgrade();
        let dialog = cx.new(|cx| {
            crate::restart::RestartDialog::new(
                client,
                host,
                false,
                status,
                kind,
                move |cx| {
                    let _ = this.update(cx, |s, cx| {
                        s.restart = None;
                        cx.notify();
                    });
                },
                None,
                cx,
            )
        });
        self.restart = Some(dialog);
        cx.notify();
    }

    pub(super) fn update_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let (restart, status) = (app.board.restart.clone(), app.server_status.clone());
        let release = status
            .as_ref()
            .and_then(crate::settings::server_staged_release);
        let busy = restart.as_ref().filter(|r| r.phase != "failed");
        let count = |k: &str| {
            status
                .as_ref()
                .and_then(|s| s.get(k))
                .and_then(|v| v.as_array())
                .map_or(0, Vec::len)
        };
        let deployed = count("deployed_commits");
        let pending = if deployed > 0 {
            deployed
        } else {
            count("new_commits")
        };
        let label = match busy {
            Some(r) => Some(
                match r.phase.as_str() {
                    "starting" => "Starting…",
                    "building_ui" => "Building the UI…",
                    "building_server" => "Building the server…",
                    "downloading" => "Downloading the release…",
                    "verifying" => "Checking the download…",
                    "installing" => "Installing the release…",
                    "restarting" => "Restarting…",
                    other => other,
                }
                .to_string(),
            ),
            None if release.is_some() => {
                Some(format!("v{} · Update", release.clone().unwrap_or_default()))
            }
            None if pending > 0 => Some(format!(
                "{pending} new commit{} · {}",
                if pending == 1 { "" } else { "s" },
                if deployed > 0 { "Update" } else { "Restart" }
            )),
            None => None,
        };
        let kind = if release.is_some() {
            crate::restart::Kind::Release
        } else if deployed > 0 {
            crate::restart::Kind::Update
        } else {
            crate::restart::Kind::Restart
        };
        label.map(|l| {
            div()
                .id("update")
                .mb(px(4.))
                .flex()
                .h(px(32.))
                .w_full()
                .items_center()
                .gap(px(10.))
                .rounded(px(6.))
                .bg(theme::alpha(theme::accent(), 0.1))
                .hover(|s| s.bg(theme::alpha(theme::accent(), 0.15)))
                .px(px(10.))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(theme::accent())
                .child(icon(
                    if busy.is_some() {
                        "loader-circle"
                    } else {
                        "rotate-cw"
                    },
                    14.,
                    theme::accent(),
                ))
                .child(div().truncate().child(huntaway_a11y::text(l)))
                .on_click(cx.listener(move |s, _, _, cx| s.open_restart(kind, cx)))
                .into_any_element()
        })
    }
}

//! Settings → Archived projects (ArchivedProjects.tsx): the archived projects of every profile on every host, newest
//! first, to unarchive (`projects.update` with `archived: false`). They are the board's, so the list follows an archive
//! or unarchive anywhere.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_client::board::Board;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::json;

use super::SettingsPage;
use super::parts::{Rich, card, error_line, panel_heading, time_ago};

impl SettingsPage {
    pub(super) fn render_archived(
        &mut self,
        board: &Board,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if board.profiles.is_empty() {
            return div().into_any_element();
        }
        let mut list: Vec<_> = board.archived.iter().cloned().collect();
        list.sort_by(|a, b| {
            b.archived_at
                .as_deref()
                .unwrap_or("")
                .cmp(a.archived_at.as_deref().unwrap_or(""))
        });
        let many_profiles = huntaway_client::page::profile_names(board).len() > 1;
        let many_hosts = {
            let mut hosts: Vec<&str> = board.profiles.iter().map(|p| &*p.host_id).collect();
            hosts.sort();
            hosts.dedup();
            hosts.len() > 1
        };
        let action = self.action("unarchive");
        let last = self.local.unarchived.clone();
        let err = action
            .error
            .as_ref()
            .zip(last.as_ref())
            .map(|(e, (_, _, name))| format!("Unarchiving {name}: {e}"));
        let this = cx.entity().downgrade();
        let rows: Vec<AnyElement> = if list.is_empty() {
            vec![
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .text_px(12.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(
                        "No archived projects. Archive one from its menu in the sidebar (right-click it) or its \
                         settings.",
                    ))
                    .into_any_element(),
            ]
        } else {
            let n = list.len();
            list.iter()
                .enumerate()
                .map(|(i, p)| {
                    let mut facts: Vec<String> = Vec::new();
                    if many_profiles
                        && let Some(pr) = board
                            .profiles
                            .iter()
                            .find(|x| x.host_id == p.host_id && x.id == p.profile_id)
                    {
                        facts.push(pr.name.clone());
                    }
                    if many_hosts && let Some(h) = board.hosts.iter().find(|h| *h.id == *p.host_id)
                    {
                        facts.push(h.name.clone());
                    }
                    if let Some(at) = &p.archived_at {
                        facts.push(format!("archived {}", time_ago(at)));
                    }
                    let busy = action.busy
                        && last
                            .as_ref()
                            .is_some_and(|(h, id, _)| *h == *p.host_id && *id == p.id);
                    let (this, host, id, name) = (
                        this.clone(),
                        p.host_id.to_string(),
                        p.id.clone(),
                        p.name.clone(),
                    );
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .py(px(10.))
                        .when(i + 1 < n, |d| d.border_b_1().border_color(theme::line()))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div().truncate().text_px(13.).child(
                                        Rich::new()
                                            .sans(&format!("{} ", p.name), theme::fg())
                                            .sans(&p.key, theme::faint())
                                            .build(),
                                    ),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_px(11.5)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(facts.join(" · "))),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("unarchive-{}", p.id)))
                                .small()
                                .disabled(busy)
                                .icon(Icon::ArchiveRestore, 13.)
                                .label("Unarchive")
                                .on_click(move |_, _, cx| {
                                    let _ = this.update(cx, |page, cx| {
                                        page.local.unarchived =
                                            Some((host.clone(), id.clone(), name.clone()));
                                        page.mutate(
                                            "unarchive",
                                            &host,
                                            "projects.update",
                                            json!({"id": id, "patch": {"archived": false}}),
                                            |_, _, _| {},
                                            cx,
                                        );
                                    });
                                }),
                        )
                        .into_any_element()
                })
                .collect()
        };
        div()
            .child(panel_heading(
                "Archived projects",
                Some(
                    "Projects taken off the board. Their tasks, worktrees and branches are kept."
                        .into(),
                ),
                None,
                false,
                vec![],
            ))
            .child(card().mt(px(20.)).children(rows))
            .children(err.map(|e| error_line(e).mt(px(8.))))
            .into_any_element()
    }
}

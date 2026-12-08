//! What a profile's form ([`ProfileForm`]) picks from lists: its agent configs in order, and the profiles whose agents may
//! use its board (hosts/profileFields.tsx).

use gpui::{
    AnyElement, IntoElement, ParentElement, SharedString, Styled, WeakEntity, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::Board;
use huntaway_protocol::domain::AgentConfig;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::Checkbox;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;

use super::configs::{agent_badge, config_dir};
use super::profile_form::ProfileForm;

/// Which of a host's configs a profile uses, in order, the first its default (`ConfigPicker`).
pub(super) fn config_picker(
    this: &WeakEntity<ProfileForm>,
    configs: &[AgentConfig],
    value: &[String],
) -> AnyElement {
    let picked: Vec<String> = value
        .iter()
        .filter(|id| configs.iter().any(|c| &c.id == *id))
        .cloned()
        .collect();
    let mut rows: Vec<&AgentConfig> = picked
        .iter()
        .filter_map(|id| configs.iter().find(|c| &c.id == id))
        .collect();
    rows.extend(configs.iter().filter(|c| !value.contains(&c.id)));
    div()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .children(rows.into_iter().enumerate().map(|(n, c)| {
            let i = picked.iter().position(|id| *id == c.id);
            let (this, id, picked2) = (this.clone(), c.id.clone(), picked.clone());
            let (this3, id3, picked3) = (this.clone(), c.id.clone(), picked.clone());
            div()
                .id(SharedString::from(format!("config-pick-{}", c.id)))
                .group("config-pick")
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(6.))
                .text_px(12.5)
                .when(n > 0, |d| d.border_t_1().border_color(theme::line()))
                .child(
                    Checkbox::new(
                        SharedString::from(format!("config-check-{}", c.id)),
                        i.is_some(),
                    )
                    .on_change(move |on, _, cx| {
                        let next: Vec<String> = if on {
                            picked2.iter().cloned().chain([id.clone()]).collect()
                        } else {
                            picked2.iter().filter(|x| **x != id).cloned().collect()
                        };
                        let _ = this.update(cx, |f, cx| {
                            f.config_ids = next;
                            cx.notify();
                        });
                    }),
                )
                .child(
                    div()
                        .when(i.is_none(), |d| d.text_color(theme::muted()))
                        .child(huntaway_a11y::text(c.name.clone())),
                )
                .children(agent_badge(c))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .mono()
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(config_dir(c)),
                )
                .when(i == Some(0) && picked.len() > 1, |d| {
                    d.child(
                        div()
                            .text_px(11.)
                            .text_color(theme::accent())
                            .child(huntaway_a11y::text("default")),
                    )
                })
                .when(i.is_some_and(|i| i > 0), |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("make-default-{}", c.id)))
                            .invisible()
                            .group_hover("config-pick", |s| s.visible())
                            .text_px(11.)
                            .text_color(theme::faint())
                            .hover(|s| s.text_color(theme::fg()))
                            .child(huntaway_a11y::text("Make default"))
                            .on_click(move |_, _, cx| {
                                let next: Vec<String> = [id3.clone()]
                                    .into_iter()
                                    .chain(picked3.iter().filter(|x| **x != id3).cloned())
                                    .collect();
                                let _ = this3.update(cx, |f, cx| {
                                    f.config_ids = next;
                                    cx.notify();
                                });
                            }),
                    )
                })
        }))
        .child(
            div()
                .id("new-config")
                .flex()
                .items_center()
                .gap(px(6.))
                .border_t_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(6.))
                .text_px(12.)
                .text_color(theme::faint())
                .cursor_pointer()
                .hover(|s| s.text_color(theme::fg()))
                .child(huntaway_widgets::icon(Icon::Plus, 12., theme::faint()))
                .child("New config…")
                .on_click({
                    let this = this.clone();
                    move |_, window, cx| {
                        this.update(cx, |f, cx| f.add_config(window, cx)).ok();
                    }
                })
                .a11y(huntaway_a11y::button("New config…")),
        )
        .into_any_element()
}

/// Which other profiles' agents may use a profile's board: by name, or `*` for all (`AccessPicker`).
pub(super) fn access_picker(
    this: &WeakEntity<ProfileForm>,
    board: &Board,
    own: &str,
    value: &[String],
) -> AnyElement {
    let all = value.iter().any(|v| v == "*");
    let mut names = huntaway_client::page::profile_names(board);
    for v in value {
        if !names.contains(v) {
            names.push(v.clone());
        }
    }
    names.retain(|n| n != own && n != "*");
    let row = |n: usize| {
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(6.))
            .text_px(12.5)
            .when(n > 0, |d| d.border_t_1().border_color(theme::line()))
    };
    let count = names.len();
    div()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .children(names.iter().enumerate().map(|(i, n)| {
            let (this, name, value) = (this.clone(), n.clone(), value.to_vec());
            row(i)
                .when(all, |d| d.opacity(0.5))
                .child(
                    Checkbox::new(
                        SharedString::from(format!("access-{n}")),
                        all || value.contains(n),
                    )
                    .disabled(all)
                    .on_change(move |on, _, cx| {
                        let next: Vec<String> = if on {
                            value.iter().cloned().chain([name.clone()]).collect()
                        } else {
                            value.iter().filter(|x| **x != name).cloned().collect()
                        };
                        let _ = this.update(cx, |f, cx| {
                            f.access = next;
                            cx.notify();
                        });
                    }),
                )
                .child(huntaway_a11y::text(n.clone()))
        }))
        .child({
            let this = this.clone();
            row(count)
                .child(
                    Checkbox::new("access-all", all).on_change(move |on, _, cx| {
                        let _ = this.update(cx, |f, cx| {
                            f.access = if on { vec!["*".into()] } else { vec![] };
                            cx.notify();
                        });
                    }),
                )
                .child(div().text_color(theme::muted()).child(huntaway_a11y::text(
                    "Every profile, including ones added later",
                )))
        })
        .into_any_element()
}

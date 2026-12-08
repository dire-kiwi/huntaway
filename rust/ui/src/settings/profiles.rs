//! Settings → Profiles (hosts/ProfilesPanel.tsx): the profiles of every host shown together by name, each with what it's
//! set up with, Edit and Delete, Add profile, and the hosts a profile isn't set up on yet; a host's own list for its
//! page (`HostProfiles`); the welcome page of a board with none. A profile's form is [`super::profile_form`]'s; its site
//! sign-ins (SiteSignIns.tsx) are G5.5's `crate::spaces::sign_ins`.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::Board;
use huntaway_protocol::domain::Profile;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::json;

use super::parts::{
    can_run_agents, card, default_agent_host, help_text, host_name, panel_heading,
    profile_config_label,
};
use super::profile_form::ProfileForm;
use super::{Dialog, SettingsPage};

/// Off: the board leaves Asana out of the profile's tasks.
pub fn uses_asana(p: &Profile) -> bool {
    p.asana_enabled
}

/// Where Add project's GitHub tab clones repositories for a profile named `name` (`defaultCloneDir`).
pub fn default_clone_dir(name: &str) -> String {
    let n = name.trim().replace('/', "-");
    if n.is_empty() || n == "." || n == ".." {
        "~".into()
    } else {
        format!("~/{n}")
    }
}

/// What a profile's row says of it, after its host.
fn profile_facts(board: &Board, p: &Profile, host: &str) -> String {
    let mut s = profile_config_label(board, host, &p.claude_config_ids);
    if let Some(m) = &p.default_model {
        s.push_str(&format!(" · {m}"));
    }
    if let Some(g) = &p.github_account {
        s.push_str(&format!(" · GitHub: {g}"));
    }
    if let Some(c) = &p.clone_dir {
        s.push_str(&format!(" · clones into {c}"));
    }
    if !uses_asana(p) {
        s.push_str(" · Asana off");
    } else if let Some(a) = &p.asana_user {
        s.push_str(&format!(" · Asana: {a}"));
    }
    if let Some(h) = &p.assistant_host {
        s.push_str(&format!(" · assistant on {}", host_name(board, h)));
    }
    if !p.agent_access.is_empty() {
        let who = if p.agent_access.iter().any(|a| a == "*") {
            "every profile".to_string()
        } else {
            p.agent_access.join(", ")
        };
        s.push_str(&format!(" · agents from {who} can use it"));
    }
    s
}

impl SettingsPage {
    pub(super) fn render_profiles(
        &mut self,
        board: &Board,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let names = huntaway_client::page::profile_names(board);
        // G5.5: no tooltip under a dialog (GPUI keeps one shown under its backdrop).
        let covered = self.dialog.is_some() || self.confirm.is_some();
        let online: Vec<_> = board
            .hosts
            .iter()
            .filter(|h| can_run_agents(h))
            .cloned()
            .collect();
        let agent_host = default_agent_host(board);
        let this = cx.entity().downgrade();
        let groups: Vec<AnyElement> = names
            .iter()
            .map(|name| {
                let rows: Vec<_> = board.profiles.iter().filter(|p| &p.name == name).cloned().collect();
                let missing: Vec<_> = online.iter().filter(|h| !rows.iter().any(|p| *p.host_id == *h.id)).collect();
                card()
                    .child(
                        div()
                            .border_b_1()
                            .border_color(theme::line())
                            .px(px(16.))
                            .py(px(10.))
                            .text_px(13.)
                            .medium()
                            .child(name.clone())
                            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).text(name.clone())),
                    )
                    .children(rows.iter().map(|p| {
                        let host = p.host_id.to_string();
                        let hname = host_name(board, &host);
                        let id = format!("{host}-{}", p.id);
                        let (edit, del) = (this.clone(), this.clone());
                        let (edit_p, edit_host) = ((*p.item).clone(), host.clone());
                        let (del_name, del_host, del_id, del_hname) = (p.name.clone(), host.clone(), p.id.clone(), hname.clone());
                        let (sign_ins, sign_ins_p) = (this.clone(), crate::spaces::sign_ins::ProfileRef {
                            host_id: host.clone(),
                            id: p.id.clone(),
                            name: p.name.clone(),
                        });
                        let sign_ins_host = hname.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(16.))
                            .py(px(10.))
                            .child(div().w(px(112.)).flex_none().truncate().text_px(12.).text_color(theme::muted()).child(huntaway_a11y::text(hname)))
                            .child(super::parts::facts(profile_facts(board, p, &host)).flex_1())
                            .child(
                                Button::new(SharedString::from(format!("signins-{id}")))
                                    .small()
                                    .ghost()
                                    .when(!covered, |b| b.title("Usernames and passwords the board types into sites in a Space"))
                                    .icon(Icon::KeyRound, 12.)
                                    .label("Site sign-ins")
                                    .on_click(move |_, _, cx| {
                                        let _ = sign_ins.update(cx, |pg, cx| {
                                            pg.open_site_sign_ins(sign_ins_p.clone(), sign_ins_host.clone(), cx)
                                        });
                                    }),
                            )
                            .child(Button::new(SharedString::from(format!("edit-{id}"))).small().ghost().label("Edit").on_click(
                                move |_, window, cx| {
                                    let _ = edit.update(cx, |pg, cx| {
                                        pg.open_profile_form(edit_host.clone(), Some(edit_p.clone()), None, window, cx)
                                    });
                                },
                            ))
                            .child(
                                Button::new(SharedString::from(format!("delete-{id}")))
                                    .small()
                                    .ghost()
                                    .title("Delete")
                                    .icon(Icon::Trash2, 13.)
                                    .on_click(move |_, _, cx| {
                                        let _ = del.update(cx, |pg, cx| {
                                            pg.ask(
                                                format!("Delete profile {del_name}"),
                                                format!(
                                                    "Delete profile \"{del_name}\" on {del_hname}, with all its projects and tasks there?"
                                                ),
                                                "Delete profile",
                                                true,
                                                del_host.clone(),
                                                "profiles.delete",
                                                json!({"id": del_id}),
                                                cx,
                                            )
                                        });
                                    }),
                            )
                    }))
                    .when(!missing.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(8.))
                                .border_t_1()
                                .border_color(theme::line())
                                .px(px(16.))
                                .py(px(8.))
                                .text_px(11.5)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("Not set up on:"))
                                .children(missing.iter().map(|h| {
                                    let (this, host, name) = (this.clone(), h.id.clone(), name.clone());
                                    div()
                                        .id(SharedString::from(format!("profile-setup-{}-{name}", h.id)))
                                        .text_color(theme::accent())
                                        .hover(|s| s.underline())
                                        .child(huntaway_a11y::text(h.name.clone()))
                                        .on_click(move |_, window, cx| {
                                            let _ = this.update(cx, |p, cx| {
                                                p.open_profile_form(host.clone(), None, Some(name.clone()), window, cx)
                                            });
                                        })
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let add = Button::new("add-profile")
            .small()
            .disabled(agent_host.is_none())
            .icon(Icon::Plus, 13.)
            .label("Add profile")
            .on_click(move |_, window, cx| {
                let Some(host) = agent_host.clone() else {
                    return;
                };
                let _ = this.update(cx, |p, cx| {
                    p.open_profile_form(host, None, None, window, cx)
                });
            });
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(huntaway_a11y::Role::Region)))
            .child(panel_heading(
                "Profiles",
                Some(
                    "A board of its own for each kind of work (work, personal), with its own projects and agent settings."
                        .into(),
                ),
                Some(help_text(&[
                    "Profiles are set up on each host and appear together by name. Each picks which of its host's agent \
                     configs (Claude Code, Codex or an ACP agent) its agents use; with more than one, new tasks ask which.",
                ])),
                false,
                vec![add.into_any_element()],
            ))
            .child(div().mt(px(20.)).flex().flex_col().gap(px(12.)).children(groups))
            .into_any_element()
    }

    /// One host's profiles, for its page (`HostProfiles`).
    pub(super) fn host_profiles(
        &mut self,
        board: &Board,
        host: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let profiles: Vec<_> = board
            .profiles
            .iter()
            .filter(|p| &*p.host_id == host)
            .cloned()
            .collect();
        let this = cx.entity().downgrade();
        let n = profiles.len();
        let host_s = host.to_string();
        div()
            .child(
                div()
                    .mb(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_px(13.).semibold().child(huntaway_a11y::text("Profiles on this host")))
                    .child(Button::new("add-host-profile").small().icon(Icon::Plus, 13.).label("Add profile").on_click({
                        let (this, host) = (this.clone(), host_s.clone());
                        move |_, window, cx| {
                            let _ = this.update(cx, |p, cx| p.open_profile_form(host.clone(), None, None, window, cx));
                        }
                    })),
            )
            .child(
                card()
                    .children(profiles.iter().enumerate().map(|(i, p)| {
                        let mut facts = profile_config_label(board, host, &p.claude_config_ids);
                        if let Some(m) = &p.default_model {
                            facts.push_str(&format!(" · {m}"));
                        }
                        let (edit, del) = (this.clone(), this.clone());
                        let (edit_p, edit_host) = ((*p.item).clone(), host_s.clone());
                        let (del_name, del_host, del_id) = (p.name.clone(), host_s.clone(), p.id.clone());
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(16.))
                            .py(px(10.))
                            .when(i + 1 < n, |d| d.border_b_1().border_color(theme::line()))
                            .child(div().w(px(112.)).flex_none().truncate().text_px(12.5).child(huntaway_a11y::text(p.name.clone())))
                            .child(super::parts::facts(facts).flex_1())
                            .child(Button::new(SharedString::from(format!("host-edit-{}", p.id))).small().ghost().label("Edit").on_click(
                                move |_, window, cx| {
                                    let _ = edit.update(cx, |pg, cx| {
                                        pg.open_profile_form(edit_host.clone(), Some(edit_p.clone()), None, window, cx)
                                    });
                                },
                            ))
                            .child(
                                Button::new(SharedString::from(format!("host-delete-{}", p.id)))
                                    .small()
                                    .ghost()
                                    .title("Delete")
                                    .icon(Icon::Trash2, 13.)
                                    .on_click(move |_, _, cx| {
                                        let _ = del.update(cx, |pg, cx| {
                                            pg.ask(
                                                format!("Delete profile {del_name}"),
                                                format!(
                                                    "Delete profile \"{del_name}\" on this host, with all its projects and tasks here?"
                                                ),
                                                "Delete profile",
                                                true,
                                                del_host.clone(),
                                                "profiles.delete",
                                                json!({"id": del_id}),
                                                cx,
                                            )
                                        });
                                    }),
                            )
                    }))
                    .when(profiles.is_empty(), |d| {
                        d.child(div().px(px(16.)).py(px(12.)).text_px(12.5).text_color(theme::faint()).child(huntaway_a11y::text("No profiles yet.")))
                    }),
            )
            .into_any_element()
    }

    /// Opens a profile's form over the page: `profile` to edit, else a new one on `host` (named `name`, to set up a
    /// profile another host has).
    /// The welcome page of a board with no profiles (Onboarding.tsx): its first profile's form, on the host new
    /// profiles go on; on a board that can't run agents, its hosts, to connect one that can.
    pub(super) fn render_onboarding(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let board = self.client.board().get();
        let welcome = |w: f32| {
            div()
                .w_full()
                .max_w(px(w))
                .rounded(px(16.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel())
                .p(px(24.))
                .child(
                    div()
                        .mb(px(4.))
                        .text_px(16.)
                        .semibold()
                        .child("Welcome to Huntaway")
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Heading(1))
                                .text("Welcome to Huntaway"),
                        ),
                )
        };
        let Some(host) = default_agent_host(&board) else {
            self.onboarding = None;
            let hosts = self.render_hosts(&board, window, cx);
            return div()
                .id("onboarding")
                .size_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .p(px(24.))
                .child(
                    welcome(672.)
                        .flex_none()
                        .m_auto()
                        .child(
                            div().mb(px(20.)).child(
                                super::parts::Para::new(
                                    "This board doesn't run agents itself. Connect a machine that can, for example your \
                                     workstation over SSH, then create a profile on it.",
                                    theme::muted(),
                                    13.,
                                    19.5,
                                ),
                            ),
                        )
                        .child(hosts),
                )
                .into_any_element();
        };
        let form = match &self.onboarding {
            Some((h, f)) if *h == host => f.clone(),
            _ => {
                let (client, page) = (self.client.clone(), cx.entity().downgrade());
                let h = host.clone();
                let f = cx.new(|cx| {
                    let mut f = ProfileForm::new(&board, client, page, h, None, None, window, cx);
                    f.inline = true;
                    f
                });
                self.onboarding = Some((host, f.clone()));
                f
            }
        };
        div()
            .id("onboarding")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .p(px(24.))
            .child(
                // Centred while it fits; taller than the window, from the top (an auto margin doesn't go below 0).
                welcome(448.)
                    .flex_none()
                    .m_auto()
                    .child(
                        div().mb(px(20.)).text_px(13.).text_color(theme::muted()).child(
                            super::parts::Rich::new()
                                .sans("Create a profile to get started. Its agents use a Claude config directory, e.g. ", theme::muted())
                                .mono("~/.claude-work", theme::muted())
                                .sans(" or ", theme::muted())
                                .mono("~/.claude-personal", theme::muted())
                                .sans(
                                    "; more (including Codex and ACP agent ones, such as Google's Antigravity) can be added \
                                     under Settings → Agent configs.",
                                    theme::muted(),
                                )
                                .build(),
                        ),
                    )
                    .child(form),
            )
            .into_any_element()
    }

    pub fn open_profile_form(
        &mut self,
        host: String,
        profile: Option<Profile>,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let board = self.client.board().get();
        let page = cx.entity().downgrade();
        let client = self.client.clone();
        let form =
            cx.new(|cx| ProfileForm::new(&board, client, page, host, profile, name, window, cx));
        self.dialog = Some(Dialog::Profile(form));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_folders_are_named_after_the_profile() {
        assert_eq!(default_clone_dir(""), "~");
        assert_eq!(default_clone_dir(" work "), "~/work");
        assert_eq!(default_clone_dir("a/b"), "~/a-b");
        assert_eq!(default_clone_dir(".."), "~");
    }
}

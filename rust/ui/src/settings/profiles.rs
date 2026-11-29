//! Settings → Profiles (hosts/ProfilesPanel.tsx) and a profile's form (hosts/ProfileForm.tsx, hosts/profileFields.tsx,
//! hosts/TintField.tsx): the profiles of every host shown together by name, each with what it's set up with, Edit and
//! Delete, Add profile, and the hosts a profile isn't set up on yet; a host's own list for its page (`HostProfiles`).
//!
//! The form has every field but these, which it keeps as they are: the reviewers and summarizers (task/Reviewers.tsx,
//! G3.5's), the Asana account (task/ExternalLinks.tsx), and picking a tint (the browser's colour picker; Reset to stock
//! theme works). Site sign-ins (SiteSignIns.tsx) are G5.5's `crate::spaces::sign_ins`.

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    WeakEntity, Window, div, prelude::*, px, rgb,
};
use huntaway_client::Client;
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_editor::{InputStyle, TextInput};
use huntaway_protocol::domain::{AgentConfig, Profile};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Checkbox, Field, Toggle, toggle_field};
use huntaway_widgets::help::Help;
use huntaway_widgets::modal::{Modal, error_box, modal_footer};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Map, Value, json};

use super::configs::{agent_badge, agent_suffix, config_dir};
use super::parts::{
    can_run_agents, card, default_agent_host, group, help_code, help_text, host_name,
    panel_heading, profile_config_label,
};
use super::{Dialog, SettingsPage};
use huntaway_a11y::A11yExt as _;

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

/// A profile's form in its dialog.
pub struct ProfileForm {
    /// On the welcome page rather than in a dialog (no Cancel).
    pub inline: bool,
    client: Client,
    page: WeakEntity<SettingsPage>,
    host: String,
    initial: Option<Profile>,
    name: Entity<TextInput>,
    dir: Entity<TextInput>,
    model: Entity<TextInput>,
    output_style: Entity<TextInput>,
    clone_dir: Entity<TextInput>,
    config_ids: Vec<String>,
    access: Vec<String>,
    github: String,
    asana: bool,
    limit_wait: bool,
    limit_switch: bool,
    merge_approval: bool,
    pr_approval: bool,
    telemetry: bool,
    telemetry_titles: bool,
    assistant_host: String,
    assistant_config: String,
    threads_config: String,
    /// None until a colour is picked (or reset), so the profile's own stays.
    tint: Option<Option<String>>,
    github_accounts: Option<huntaway_client::query::Query>,
    busy: bool,
    error: Option<String>,
}

fn input(
    window: &mut Window,
    cx: &mut Context<ProfileForm>,
    text: &str,
    placeholder: &str,
    mono: bool,
) -> Entity<TextInput> {
    let e = cx.new(|cx| {
        let mut style = InputStyle::field();
        if mono {
            style.font_family = theme::MONO.into();
        }
        TextInput::new(window, cx)
            .with_style(style)
            .with_text(text)
            .with_placeholder(placeholder.to_string())
    });
    cx.observe(&e, |_, _, cx| cx.notify()).detach();
    e
}

impl ProfileForm {
    #[allow(clippy::too_many_arguments)]
    fn new(
        _board: &Board,
        client: Client,
        page: WeakEntity<SettingsPage>,
        host: String,
        initial: Option<Profile>,
        preset: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let i = initial.as_ref();
        let name = i
            .map(|p| p.name.clone())
            .or(preset.clone())
            .unwrap_or_default();
        let name_input = input(window, cx, &name, "work / personal", false);
        if preset.is_some() {
            name_input.update(cx, |n, cx| n.set_disabled(true, window, cx));
        }
        let github_accounts = Some(client.query(
            &host,
            "profiles.githubAccounts",
            Value::Null,
            QueryOptions::default(),
        ));
        if let Some(q) = &github_accounts {
            let state = q.state.clone();
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                let mut changes = state.changes();
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
        Self {
            inline: false,
            name: name_input,
            dir: input(window, cx, "~/.claude", "", true),
            model: input(
                window,
                cx,
                &i.and_then(|p| p.default_model.clone()).unwrap_or_default(),
                "claude default",
                false,
            ),
            output_style: input(
                window,
                cx,
                &i.and_then(|p| p.default_output_style.clone().flatten())
                    .unwrap_or_default(),
                "Claude Code's settings",
                false,
            ),
            clone_dir: input(
                window,
                cx,
                &i.and_then(|p| p.clone_dir.clone()).unwrap_or_default(),
                "",
                true,
            ),
            config_ids: i.map(|p| p.claude_config_ids.clone()).unwrap_or_default(),
            access: i.map(|p| p.agent_access.clone()).unwrap_or_default(),
            github: i.and_then(|p| p.github_account.clone()).unwrap_or_default(),
            asana: i.is_none_or(uses_asana),
            limit_wait: i.is_some_and(|p| p.limit_wait),
            limit_switch: i.is_some_and(|p| p.limit_switch),
            merge_approval: i.is_some_and(|p| p.merge_approval),
            pr_approval: i.is_some_and(|p| p.require_pr_approval),
            telemetry: i.is_some_and(|p| p.telemetry),
            telemetry_titles: i.is_none_or(|p| p.telemetry_titles),
            assistant_host: i.and_then(|p| p.assistant_host.clone()).unwrap_or_default(),
            assistant_config: i
                .and_then(|p| p.assistant_config_id.clone())
                .unwrap_or_default(),
            threads_config: i
                .and_then(|p| p.threads_config_id.clone())
                .unwrap_or_default(),
            tint: None,
            github_accounts,
            client,
            page,
            host,
            initial,
            busy: false,
            error: None,
        }
    }

    fn close(&self, cx: &mut App) {
        let _ = self.page.update(cx, |p, cx| {
            p.dialog = None;
            cx.notify();
        });
    }

    fn host_configs(&self, board: &Board) -> Vec<AgentConfig> {
        board
            .claude_configs
            .iter()
            .filter(|c| *c.host_id == *self.host)
            .map(|c| (*c.item).clone())
            .collect()
    }

    /// Whether the profile can say where its assistant runs: on this board's own host, with linked hosts to run it.
    fn placing(&self, board: &Board) -> bool {
        let on_board_host = board
            .hosts
            .iter()
            .find(|h| h.id == self.host)
            .is_some_and(|h| h.local);
        let others = board.hosts.iter().any(|h| !h.local && h.connected);
        on_board_host
            && (others
                || self
                    .initial
                    .as_ref()
                    .is_some_and(|p| p.assistant_host.is_some()))
    }

    /// What the form saves: the fields `profiles.create` and `profiles.update` take.
    fn fields(&self, board: &Board, cx: &App) -> Map<String, Value> {
        let text = |e: &Entity<TextInput>| e.read(cx).text();
        let configs = self.host_configs(board);
        let pick = !configs.is_empty();
        let own: Vec<&String> = self
            .config_ids
            .iter()
            .filter(|id| configs.iter().any(|c| &c.id == *id))
            .collect();
        let thread_pick = |id: &str| -> Value {
            if own.iter().any(|o| o.as_str() == id) {
                id.into()
            } else {
                Value::Null
            }
        };
        let opt = |s: String| if s.is_empty() { Value::Null } else { s.into() };
        let initial = self.initial.as_ref();
        let summarizers = match initial {
            Some(p) if !p.summarizers.is_empty() => {
                serde_json::to_value(&p.summarizers).unwrap_or_default()
            }
            _ => json!([{"claude_config_id": null, "model": null, "effort": null}]),
        };
        let mut f = Map::new();
        f.insert("default_model".into(), opt(text(&self.model)));
        f.insert(
            "default_output_style".into(),
            opt(text(&self.output_style).trim().to_string()),
        );
        f.insert("claude_config_ids".into(), json!(self.config_ids));
        f.insert("agent_access".into(), json!(self.access));
        f.insert("github_account".into(), opt(self.github.clone()));
        f.insert(
            "clone_dir".into(),
            opt(text(&self.clone_dir).trim().to_string()),
        );
        f.insert("asana_enabled".into(), self.asana.into());
        f.insert("limit_wait".into(), self.limit_wait.into());
        f.insert("limit_switch".into(), self.limit_switch.into());
        f.insert(
            "reviewers".into(),
            initial.map_or(json!([]), |p| {
                serde_json::to_value(&p.reviewers).unwrap_or_default()
            }),
        );
        f.insert("summarizers".into(), summarizers);
        f.insert("merge_approval".into(), self.merge_approval.into());
        f.insert("require_pr_approval".into(), self.pr_approval.into());
        if let Some(t) = &self.tint {
            f.insert("tint".into(), t.clone().map_or(Value::Null, Value::from));
        }
        if self.placing(board) {
            f.insert("assistant_host".into(), opt(self.assistant_host.clone()));
        }
        if pick {
            f.insert(
                "assistant_config_id".into(),
                thread_pick(&self.assistant_config),
            );
            f.insert(
                "threads_config_id".into(),
                thread_pick(&self.threads_config),
            );
        }
        f
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        if self.busy || name.is_empty() {
            return;
        }
        let board = self.client.board().get();
        let pick = !self.host_configs(&board).is_empty();
        let mut fields = self.fields(&board, cx);
        let dir = self.dir.read(cx).text().trim().to_string();
        let (client, host, initial) =
            (self.client.clone(), self.host.clone(), self.initial.clone());
        let telemetry = (self.telemetry, self.telemetry_titles);
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r: Result<(), String> = async {
                // With no configs on the host, the folder typed becomes its first, named after the profile.
                if !pick {
                    let made = client
                        .mutate(
                            &host,
                            "configs.create",
                            json!({"config": {"name": name, "config_dir": dir}}),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    fields.insert("claude_config_ids".into(), json!([made["id"]]));
                }
                match &initial {
                    Some(p) => {
                        let mut patch = Map::new();
                        patch.insert("name".into(), name.clone().into());
                        patch.extend(fields);
                        patch.insert("telemetry".into(), telemetry.0.into());
                        patch.insert("telemetry_titles".into(), telemetry.1.into());
                        client
                            .mutate(
                                &host,
                                "profiles.update",
                                json!({"id": p.id, "patch": patch}),
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    None => {
                        let mut profile = Map::new();
                        profile.insert("name".into(), name.clone().into());
                        profile.extend(fields);
                        client
                            .mutate(&host, "profiles.create", json!({"profile": profile}))
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                }
                Ok(())
            }
            .await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(()) => f.close(cx),
                    Err(e) => f.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// A toggle that sets one of the form's switches.
fn switch(
    this: &WeakEntity<ProfileForm>,
    id: &'static str,
    on: bool,
    label: &'static str,
    help: &'static str,
    set: fn(&mut ProfileForm, bool),
) -> AnyElement {
    let this = this.clone();
    toggle_field(
        Toggle::new(id, on, label).on_change(move |v, _, cx| {
            let _ = this.update(cx, |f, cx| {
                set(f, v);
                cx.notify();
            });
        }),
        Help::new(SharedString::from(format!("help-{id}")), label)
            .child(div().child(huntaway_a11y::text(help))),
    )
    .into_any_element()
}

impl Render for ProfileForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.client.board().get();
        let this = cx.entity().downgrade();
        let hosts: Vec<_> = board
            .hosts
            .iter()
            .filter(|h| can_run_agents(h))
            .cloned()
            .collect();
        let configs = self.host_configs(&board);
        let pick = !configs.is_empty();
        let own: Vec<AgentConfig> = self
            .config_ids
            .iter()
            .filter_map(|id| configs.iter().find(|c| &c.id == id).cloned())
            .collect();
        let name_text = self.name.read(cx).text();
        self.clone_dir.update(cx, |i, cx| {
            i.set_placeholder(default_clone_dir(&name_text), cx)
        });
        let editing = self.initial.is_some();
        let title = match &self.initial {
            Some(_) => format!("Edit profile on {}", host_name(&board, &self.host)),
            None => "Add profile".into(),
        };
        let select_box = |s: Select| super::parts::select_style(s);

        // Host (a new profile, with several hosts to put it on).
        let host_field = (!editing && hosts.len() > 1).then(|| {
            let this = this.clone();
            Field::new("Host").child(select_box(
                Select::new(
                    "profile-host",
                    self.host.clone(),
                    hosts
                        .iter()
                        .map(|h| {
                            SelectOption::new(
                                h.id.clone(),
                                format!("{}{}", h.name, if h.local { " (this host)" } else { "" }),
                            )
                        })
                        .collect(),
                )
                .on_change(move |v, _, cx| {
                    let _ = this.update(cx, |f, cx| {
                        f.host = v.to_string();
                        f.config_ids.clear();
                        cx.notify();
                    });
                }),
            ))
        });

        // Theme tint.
        let tint = match &self.tint {
            Some(t) => t.clone(),
            None => self.initial.as_ref().and_then(|p| p.tint.clone()),
        };
        let tint_field = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().text_tw_xs().medium().text_color(theme::muted()).child(huntaway_a11y::text("Theme tint")))
                    .child(Help::new("help-tint", "Theme tint").child(div().child(
                        huntaway_a11y::text("The board takes on this colour's hue while this profile is the one in the sidebar, in every browser."),
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_px(12.5)
                            .text_color(theme::fg())
                            .child(
                                div()
                                    .h(px(28.))
                                    .w(px(40.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme::line())
                                    .bg(theme::panel())
                                    .p(px(2.))
                                    // Chromium's swatch inside a colour input: 2px in from the sides, 5px from the top
                                    // and bottom; the board's default tint (`DEFAULT_TINT`) while it has none.
                                    .child(div().size_full().px(px(2.)).py(px(5.)).child(div().size_full().bg(
                                        tint.as_deref()
                                            .and_then(|t| u32::from_str_radix(t.trim_start_matches('#'), 16).ok())
                                            .map_or(rgb(0x7c7cf8), rgb),
                                    ))),
                            )
                            .child(
                                div()
                                    .mono()
                                    .text_px(12.)
                                    .child(tint.clone().unwrap_or_else(|| "Stock theme".into())),
                            ),
                    )
                    .child(Button::new("reset-tint").small().disabled(tint.is_none()).label("Reset to stock theme").on_click({
                        let this = this.clone();
                        move |_, _, cx| {
                            let _ = this.update(cx, |f, cx| {
                                f.tint = Some(None);
                                cx.notify();
                            });
                        }
                    })),
            );

        // Agents.
        let mut agents: Vec<AnyElement> = Vec::new();
        if pick {
            agents.push(
                Field::new("Agent configs")
                    .help(Help::new("help-agent-configs", "Agent configs").child(div().child(
                        huntaway_a11y::text("The ones its agents can use; projects can pick their own. With more than one, new tasks ask which, starting with the default."),
                    )))
                    .child(config_picker(&this, &configs, &self.config_ids))
                    .into_any_element(),
            );
        } else {
            agents.push(
                Field::new("Claude config directory")
                    .help(Help::new("help-config-dir", "Claude config directory").child(help_code(&[
                        (false, "On that host. Saved as a Claude config named after the profile, and passed as "),
                        (true, "CLAUDE_CONFIG_DIR"),
                        (false, ", so it has its own login, settings and history."),
                    ])))
                    .child(self.dir.clone())
                    .into_any_element(),
            );
        }
        agents.push(
            Field::new("Default model")
                .help(Help::new("help-default-model", "Default model").child(div().child(
                    huntaway_a11y::text("The model its agents run, unless a project or a thread has its own. Blank follows the host's agent defaults."),
                )))
                .child(self.model.clone())
                .into_any_element(),
        );
        agents.push(
            Field::new("Output style")
                .help(Help::new("help-output-style", "Output style").child(help_code(&[
                    (false, "How its Claude agents write their replies (Claude Code's "),
                    (true, "/output-style"),
                    (
                        false,
                        ": Explanatory, Learning, or a style of yours), unless a project has its own or a task picks one with ",
                    ),
                    (true, "/output-style"),
                    (
                        false,
                        ". Review threads keep Claude Code's. Blank follows Claude Code's settings. Codex has no output styles.",
                    ),
                ])))
                // Its `<datalist>` after it: `space-y-1.5` puts 6px under the input.
                .child(div().pb(px(6.)).child(self.output_style.clone()))
                .into_any_element(),
        );
        if pick && !own.is_empty() {
            let label = |c: &AgentConfig| format!("{}{}", c.name, agent_suffix(c));
            let thread_select =
                |id: &'static str, value: &str, set: fn(&mut ProfileForm, String)| {
                    let this = this.clone();
                    let value = if own.iter().any(|c| c.id == value) {
                        value.to_string()
                    } else {
                        String::new()
                    };
                    let mut options = vec![SelectOption::new(
                        "",
                        format!("Default ({})", label(&own[0])),
                    )];
                    options.extend(
                        own.iter()
                            .map(|c| SelectOption::new(c.id.clone(), label(c))),
                    );
                    select_box(Select::new(id, value, options).on_change(move |v, _, cx| {
                        let _ = this.update(cx, |f, cx| {
                            set(f, v.to_string());
                            cx.notify();
                        });
                    }))
                };
            agents.push(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div().flex_1().min_w_0().child(
                            Field::new("Assistant agent")
                                .help(Help::new("help-assistant-agent", "Assistant agent").child(help_code(&[
                                    (
                                        false,
                                        "The config the assistant and its routines start a conversation with. A thread that has started keeps its agent until you send ",
                                    ),
                                    (true, "/new"),
                                    (false, " in it."),
                                ])))
                                .child(thread_select("assistant-config", &self.assistant_config, |f, v| f.assistant_config = v)),
                        ),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Field::new("Threads agent")
                                .help(Help::new("help-threads-agent", "Threads agent").child(help_code(&[
                                    (
                                        false,
                                        "The config the pens thread and each pen's own thread start a conversation with. A thread that has started keeps its agent until you send ",
                                    ),
                                    (true, "/new"),
                                    (false, " in it."),
                                ])))
                                .child(thread_select("threads-config", &self.threads_config, |f, v| f.threads_config = v)),
                        ),
                    )
                    .into_any_element(),
            );
        }
        agents.push(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().text_tw_xs().medium().text_color(theme::muted()).child(huntaway_a11y::text("When a config runs out of usage")))
                .child(switch(
                    &this,
                    "limit-wait",
                    self.limit_wait,
                    "Wait for the limit to reset, then carry on",
                    "A task whose agent runs out waits in In progress until the limit resets and then carries on, and a task started on a config that's out waits for it too. Off, it needs your attention, and offers to carry on once the limit resets.",
                    |f, v| f.limit_wait = v,
                ))
                .child(switch(
                    &this,
                    "limit-switch",
                    self.limit_switch,
                    "Start new tasks on the next config with room",
                    "A task that hasn't started yet starts on the next of its configs (of the same agent) that isn't out, instead of its own.",
                    |f, v| f.limit_switch = v,
                ))
                .into_any_element(),
        );

        // GitHub and Asana.
        let accounts = self
            .github_accounts
            .as_ref()
            .and_then(|q| q.state.get().value)
            .map(|r| r.map_err(|e| e.to_string()));
        let list: Vec<Value> = accounts
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .and_then(|v| v["accounts"].as_array().cloned())
            .unwrap_or_default();
        let list_err = match &accounts {
            Some(Err(e)) => Some(e.clone()),
            Some(Ok(v)) => v["error"].as_str().map(String::from),
            None => None,
        };
        let active = list
            .iter()
            .find(|a| {
                a["active"].as_bool() == Some(true) && a["host"].as_str() == Some("github.com")
            })
            .or_else(|| list.iter().find(|a| a["active"].as_bool() == Some(true)))
            .and_then(|a| a["account"].as_str())
            .map(String::from);
        let mut gh_options = vec![SelectOption::new(
            "",
            format!(
                "gh's active account{}",
                active.map(|a| format!(" ({a})")).unwrap_or_default()
            ),
        )];
        gh_options.extend(list.iter().map(|a| {
            let account = a["account"].as_str().unwrap_or_default();
            SelectOption::new(
                account.to_string(),
                format!(
                    "{account}{}",
                    if a["ok"].as_bool() == Some(false) {
                        " (login not working)"
                    } else {
                        ""
                    }
                ),
            )
        }));
        let missing = !self.github.is_empty()
            && accounts.is_some()
            && !list
                .iter()
                .any(|a| a["account"].as_str() == Some(&self.github));
        if missing || (!self.github.is_empty() && accounts.is_none()) {
            gh_options.push(SelectOption::new(
                self.github.clone(),
                format!(
                    "{}{}",
                    self.github,
                    if missing {
                        " (not signed in to gh)"
                    } else {
                        ""
                    }
                ),
            ));
        }
        let github = {
            let this = this.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(select_box(
                    Select::new("github-account", self.github.clone(), gh_options).on_change(
                        move |v, _, cx| {
                            let _ = this.update(cx, |f, cx| {
                                f.github = v.to_string();
                                cx.notify();
                            });
                        },
                    ),
                ))
                .children(list_err.map(|e| {
                    div()
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(format!(
                            "Couldn't list gh's accounts: {e}"
                        )))
                }))
                .when(
                    accounts.as_ref().is_some_and(|r| r.is_ok()) && list.is_empty(),
                    |d| {
                        d.child(div().text_px(11.5).text_color(theme::faint()).child(
                            huntaway_a11y::text(
                                "gh isn't signed in to any accounts on this host (gh auth login).",
                            ),
                        ))
                    },
                )
        };
        let github_group = vec![
            Field::new("GitHub account")
                .help(Help::new("help-github", "GitHub account").child(div().child(
                    huntaway_a11y::text("The account its agents act as on GitHub through their gh tools (pull requests, issues, the API, pushes over HTTPS), from gh's logins on this host. Projects can pick their own."),
                )))
                .child(github)
                .into_any_element(),
            Field::new("Clone folder")
                .help(Help::new("help-clone", "Clone folder").child(div().child(
                    huntaway_a11y::text("Where Add project's GitHub tab clones repositories on this host, each into a folder named after it."),
                )))
                .child(self.clone_dir.clone())
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(switch(
                    &this,
                    "asana",
                    self.asana,
                    "Link tasks to Asana tasks",
                    "Finds the Asana tasks you link tasks to, with a personal access token kept on this host. Off, the board leaves Asana out of this profile's tasks; a token it has is kept for when it's turned on again.",
                    |f, v| f.asana = v,
                ))
                .when(self.asana && !editing, |d| {
                    d.child(
                        div()
                            .text_tw_xs()
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("Connect it with a personal access token once the profile is created.")),
                    )
                })
                .into_any_element(),
        ];

        let review_group = vec![
            switch(
                &this,
                "merge-approval",
                self.merge_approval,
                "Approve each merge first",
                "A task moved to Ready for merge has its agent summarize what will be merged, and merges only once you approve it in its thread. Off, its agent merges without asking you first.",
                |f, v| f.merge_approval = v,
            ),
            switch(
                &this,
                "pr-approval",
                self.pr_approval,
                "Require GitHub approval before Ready for merge",
                "A task can only be moved to Ready for merge once its pull request has an approving review on GitHub.",
                |f, v| f.pr_approval = v,
            ),
        ];

        // Access.
        let mut access_group = vec![
            Field::new("Agents from other profiles")
                .help(Help::new("help-access", "Agents from other profiles").child(div().child(
                    huntaway_a11y::text("Agents in these profiles can list, read, create and change this profile's projects and tasks with their board tools. Tasks they create here run with this profile's agent configs."),
                )))
                .child(access_picker(&this, &board, name_text.trim(), &self.access))
                .into_any_element(),
        ];
        if self.placing(&board) {
            let local = board.hosts.iter().find(|h| h.local);
            let others: Vec<_> = board
                .hosts
                .iter()
                .filter(|h| !h.local && h.connected)
                .collect();
            let mut options = vec![SelectOption::new(
                "",
                format!(
                    "This host{}",
                    local.map(|h| format!(" ({})", h.name)).unwrap_or_default()
                ),
            )];
            options.extend(
                others
                    .iter()
                    .map(|h| SelectOption::new(h.id.clone(), h.name.clone())),
            );
            if !self.assistant_host.is_empty()
                && !others.iter().any(|h| h.id == self.assistant_host)
            {
                let picked = board.hosts.iter().find(|h| h.id == self.assistant_host);
                options.push(SelectOption::new(
                    self.assistant_host.clone(),
                    picked.map_or("A host that's gone".into(), |h| {
                        format!("{} (offline)", h.name)
                    }),
                ));
            }
            let this = this.clone();
            access_group.push(
                Field::new("Assistant host")
                    .help(Help::new("help-assistant-host", "Assistant host").children(help_text(&[
                        "Where the profile's assistant runs: another machine linked over SSH keeps its credentials, and its agents, off this one. That host needs a profile of the same name.",
                        "Let its agents use this board in Settings → Hosts, so it can create and message tasks here. Its routines are that host's too: those made on this one don't run while it's there.",
                    ])))
                    .child(select_box(Select::new("assistant-host", self.assistant_host.clone(), options).on_change(
                        move |v, _, cx| {
                            let _ = this.update(cx, |f, cx| {
                                f.assistant_host = v.to_string();
                                cx.notify();
                            });
                        },
                    )))
                    .into_any_element(),
            );
        }
        if editing {
            let titles = {
                let this = this.clone();
                Toggle::new(
                    "telemetry-titles",
                    self.telemetry_titles,
                    "Include task titles",
                )
                .on_change(move |v, _, cx| {
                    let _ = this.update(cx, |f, cx| {
                        f.telemetry_titles = v;
                        cx.notify();
                    });
                })
            };
            access_group.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(switch(
                        &this,
                        "telemetry",
                        self.telemetry,
                        "Send this profile's tasks to telemetry",
                        "Its tasks' runs, costs, prompts, reviews and merges go to the ClickHouse set up in the host's Telemetry settings, if it has one: ids, keys, models, tools, counts and times, never prompts, messages, tool input or output, or diffs. Off, nothing about its tasks is sent.",
                        |f, v| f.telemetry = v,
                    ))
                    .when(self.telemetry, |d| d.child(titles))
                    .into_any_element(),
            );
        }

        let named = !name_text.trim().is_empty();
        let (close, submit, cancel, save) =
            (this.clone(), this.clone(), this.clone(), this.clone());
        let body = div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .children(host_field)
                .child(Field::new("Name").child(self.name.clone()))
                .child(tint_field)
                .child(group("Agents", None, agents))
                .child(group("GitHub and Asana", None, github_group))
                .child(group(
                    "Review and merging",
                    Some(help_text(&[
                        "What its projects do, unless a project chooses its own in its Review and Pull requests settings.",
                    ])),
                    review_group,
                ))
                .child(group("Access", None, access_group));
        let inline = self.inline;
        let footer = modal_footer()
            .children(self.error.clone().map(error_box))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .when(!inline, |d| {
                        d.child(
                            Button::new("profile-cancel")
                                .ghost()
                                .label("Cancel")
                                .on_click(move |_, _, cx| {
                                    let _ = cancel.update(cx, |f, cx| f.close(cx));
                                }),
                        )
                    })
                    .child(
                        Button::new("profile-save")
                            .primary()
                            .disabled(!named || self.busy)
                            .when(self.busy, |b| {
                                b.child(huntaway_widgets::loading::spinner(13., theme::fg()))
                            })
                            .label(if editing { "Save" } else { "Create profile" })
                            .on_click(move |_, _, cx| {
                                let _ = save.update(cx, |f, cx| f.submit(cx));
                            }),
                    ),
            );
        // The welcome page's form (Onboarding.tsx) is on the page, not in a dialog.
        if inline {
            return div()
                .flex()
                .flex_col()
                .gap(px(20.))
                .child(body)
                .child(footer)
                .into_any_element();
        }
        Modal::new("profile-form", title, move |_, cx| {
            let _ = close.update(cx, |f, cx| f.close(cx));
        })
        .on_submit(move |_, cx| {
            let _ = submit.update(cx, |f, cx| f.submit(cx));
        })
        .child(body)
        .footer(footer, 20.)
        .into_any_element()
    }
}

/// Which of a host's configs a profile uses, in order, the first its default (`ConfigPicker`).
fn config_picker(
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
                .flex()
                .items_center()
                .gap(px(6.))
                .border_t_1()
                .border_color(theme::line())
                .px(px(12.))
                .py(px(6.))
                .text_px(12.)
                .text_color(theme::faint())
                .child(huntaway_widgets::icon(Icon::Plus, 12., theme::faint()))
                .child(huntaway_a11y::text("New config…")),
        )
        .into_any_element()
}

/// Which other profiles' agents may use a profile's board: by name, or `*` for all (`AccessPicker`).
fn access_picker(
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

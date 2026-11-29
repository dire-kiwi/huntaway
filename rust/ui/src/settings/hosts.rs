//! Settings → Hosts (Hosts.tsx, hosts/HostRow.tsx, hosts/NearbyHosts.tsx): the machines whose projects and agents this
//! board shows, each with its link's state, version, what it's for (`host.updateSettings`'s `role`, on that host), its
//! Mesh and uplink switches (`hub.hosts.update`), Configure (its page), Rename and Remove; the hosts found nearby
//! (`hub.hosts.discover`), and the scratch task host of a board that can't run agents.
//!
//! Not ported yet: Add host and Connect from elsewhere (hosts/AddHost.tsx's dialogs), and the version line's Update
//! (hosts/hostUpdate.ts, which follows a cluster's update to its end).

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_a11y::A11yExt as _;
use huntaway_editor::{InputEvent, InputStyle};
use huntaway_protocol::host::Host;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Field, Toggle, toggle_field};
use huntaway_widgets::help::Help;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw};
use serde_json::{Value, json};

use super::parts::{
    can_run_agents, card, dot, error_line, help_code, help_text, panel_heading, time_ago,
};
use super::{SettingsPage, View};

fn mode_label(m: &str) -> &str {
    match m {
        "local" => "this host",
        "outbound" => "linked by URL",
        "inbound" => "dials in",
        "ssh" => "over SSH",
        "reverse" => "links this host",
        "hub" => "this host dials in to it",
        "mesh" => "in the mesh",
        m => m,
    }
}

/// What a host is for: its own setting as its board has it, else what it said when it connected.
pub fn role_of(board: &Board, host: &Host) -> &'static str {
    let own = board
        .host_settings
        .get(&host.id)
        .and_then(|s| s.role)
        .map(|r| r == huntaway_protocol::domain::HostRole::Access);
    match own.unwrap_or(host.role.as_deref() == Some("access")) {
        true => "access",
        false => "projects",
    }
}

/// Where the link stands, as the hub says, beside its name: its label and the dot's colour.
pub fn status_of(host: &Host) -> (&'static str, gpui::Hsla) {
    let (green, red, amber) = (
        tw::emerald_400().into(),
        tw::red_400().into(),
        tw::amber_400().into(),
    );
    if host.local {
        return if host.connected {
            ("Connected", green)
        } else {
            ("Reconnecting…", red)
        };
    }
    match host.status.as_deref() {
        Some("needs_update") => ("Needs an update", amber),
        Some("refused") => ("Refused", red),
        Some("connecting") => ("Connecting…", amber),
        Some("offline") => ("Offline", red),
        _ if host.connected => ("Connected", green),
        _ => ("Connecting…", amber),
    }
}

fn short(c: Option<&str>) -> Option<String> {
    c.map(|c| c.chars().take(7).collect())
}

/// The version line (`HostVersion`): what the host runs, and whether it needs an update. `mt` is its `mt-0.5`, which
/// collapses into the margin above it on a host's page (`space-y-1`, a block box).
pub fn host_version(board: &Board, host: &Host, mt: f32) -> Option<AnyElement> {
    let outdated = host.status.as_deref() == Some("needs_update");
    if host.version.is_none() && !outdated {
        return None;
    }
    let local = board.hosts.iter().find(|h| h.local);
    let behind = !host.local
        && host.commit.is_some()
        && local.and_then(|l| l.commit.as_ref()).is_some()
        && host.commit != local.and_then(|l| l.commit.clone());
    Some(
        div()
            .mt(px(mt))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_px(11.5)
            .line_height(px(17.25))
            .text_color(theme::faint())
            .children(host.version.as_ref().map(|v| {
                let mut s = format!("v{v}");
                if let Some(p) = host.protocol {
                    s.push_str(&format!(" · protocol {p}"));
                }
                if let Some(c) = short(host.commit.as_deref()) {
                    s.push_str(&format!(" · {c}"));
                }
                div().h(px(17.)).mono().child(huntaway_a11y::text(s))
            }))
            .when(outdated, |d| {
                d.child(
                    div()
                        .rounded(px(4.))
                        .bg(theme::alpha(
                            theme::status(huntaway_widgets::Status::NeedsAttention),
                            0.15,
                        ))
                        .px(px(6.))
                        .py(px(1.))
                        .text_color(tw::amber_300())
                        .child(huntaway_a11y::text("Needs an update")),
                )
            })
            .when(behind && !outdated, |d| {
                d.child(
                    div()
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "differs from this board ({})",
                            short(local.and_then(|l| l.commit.as_deref())).unwrap_or_default()
                        ))),
                )
            })
            .into_any_element(),
    )
}

impl SettingsPage {
    /// Add host's dialog, by URL with `url` filled in (a nearby host's Link), else over SSH.
    pub(super) fn open_add_host(&mut self, url: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let (client, page) = (self.client.clone(), cx.entity().downgrade());
        let form = cx.new(|cx| super::hosts_add::AddHostForm::new(client, page, url, window, cx));
        self.dialog = Some(super::Dialog::AddHost(form));
        cx.notify();
    }

    /// Connect from elsewhere's dialog.
    pub(super) fn open_join(&mut self, cx: &mut Context<Self>) {
        let (client, page) = (self.client.clone(), cx.entity().downgrade());
        let form = cx.new(|cx| super::hosts_add::JoinForm::new(client, page, cx));
        self.dialog = Some(super::Dialog::Join(form));
        cx.notify();
    }

    pub(super) fn render_hosts(
        &mut self,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<AnyElement> = board
            .hosts
            .iter()
            .map(|h| self.host_row(board, h, window, cx))
            .collect();
        let nearby = self.nearby_hosts(board, cx);
        let scratch = self.scratch_host_row(board, cx);
        div()
            .child(panel_heading(
                "Hosts",
                Some("The machines whose projects and agents this board shows.".into()),
                Some(vec![
                    div()
                        .child(huntaway_a11y::text(
                            "Each host keeps its own projects, tasks and agent threads. Any other board linked to a \
                             host sees the same data.",
                        ))
                        .into_any_element(),
                    div()
                        .child(
                            super::parts::Rich::new()
                                .sans("Configure", theme::muted())
                                .sans(
                                    " opens a host's page: its agent defaults, agent configs, profiles, terminal \
                                     tools and server.",
                                    theme::muted(),
                                )
                                .build(),
                        )
                        .into_any_element(),
                ]),
                false,
                vec![
                    Button::new("connect-elsewhere")
                        .small()
                        .ghost()
                        .icon(Icon::KeyRound, 13.)
                        .label("Connect from elsewhere")
                        .on_click(cx.listener(|p, _, _, cx| p.open_join(cx)))
                        .into_any_element(),
                    Button::new("add-host")
                        .small()
                        .icon(Icon::Plus, 13.)
                        .label("Add host")
                        .on_click(cx.listener(|p, _, window, cx| p.open_add_host(None, window, cx)))
                        .into_any_element(),
                ],
            ))
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(rows)
                    .child(nearby)
                    .children(scratch),
            )
            .into_any_element()
    }

    fn host_row(
        &mut self,
        board: &Board,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (label, color) = status_of(host);
        let away =
            !host.local && host.status.is_some() && host.status.as_deref() != Some("connected");
        let through = host.through.clone().flatten().and_then(|t| {
            board
                .hosts
                .iter()
                .find(|h| h.id == t)
                .map(|h| h.name.clone())
        });
        let mut facts = match (&through, host.mode.as_str()) {
            (Some(t), "mesh") => format!("through {t}"),
            _ => mode_label(&host.mode).to_string(),
        };
        if let Some(u) = &host.url {
            facts.push_str(&format!(" · {u}"));
        }
        if away {
            facts.push_str(&format!(" · {}", label.to_lowercase()));
            if let Some(Some(r)) = &host.status_reason {
                facts.push_str(&format!(": {r}"));
            }
        }
        if !host.connected
            && let Some(seen) = &host.last_seen
        {
            facts.push_str(&format!(" · last seen {}", time_ago(seen)));
        }
        if host.connected && host.agents == Some(false) {
            facts.push_str(" · board only (can't run agents)");
        }
        let this = cx.entity().downgrade();
        let renaming = self.local.renaming.as_deref() == Some(host.id.as_str());
        let rename_action = self.action(&format!("rename-{}", host.id));
        let name: AnyElement = if renaming {
            let id = host.id.clone();
            let input = self.input(&format!("rename-{id}"), window, cx, |i| {
                let mut style = InputStyle::field();
                style.height = Some(px(28.));
                i.with_style(style)
            });
            div().max_w(px(320.)).child(input).into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_px(13.)
                .medium()
                .child(huntaway_a11y::text(host.name.clone()))
                .child(dot(6., color).a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Text).title(label)))
                .into_any_element()
        };
        let id = host.id.clone();
        let mut buttons: Vec<AnyElement> = vec![
            Button::new(SharedString::from(format!("configure-{id}")))
                .small()
                .label("Configure")
                .on_click({
                    let (this, id) = (this.clone(), id.clone());
                    move |_, _, cx| {
                        let _ = this.update(cx, |p, cx| {
                            p.go(
                                View::Host {
                                    host_id: id.clone(),
                                },
                                false,
                                cx,
                            )
                        });
                    }
                })
                .into_any_element(),
        ];
        if !host.local && host.mode != "mesh" {
            let name = host.name.clone();
            buttons.push(
                Button::new(SharedString::from(format!("rename-{id}")))
                    .small()
                    .ghost()
                    .disabled(rename_action.busy)
                    .label("Rename")
                    .on_click({
                        let (this, id, name) = (this.clone(), id.clone(), name.clone());
                        move |_, window, cx| {
                            let _ = this.update(cx, |p, cx| p.start_rename(&id, &name, window, cx));
                        }
                    })
                    .into_any_element(),
            );
            buttons.push(
                Button::new(SharedString::from(format!("remove-{id}")))
                    .small()
                    .ghost()
                    .title("Remove from this board (its data stays on the host)")
                    .aria_label(format!("Remove {}", host.name))
                    .icon(Icon::Trash2, 13.)
                    .on_click({
                        let (this, id, name) = (this.clone(), id.clone(), name.clone());
                        move |_, _, cx| {
                            let _ = this.update(cx, |p, cx| {
                                let hub = p.client.board().get().local_host_id.unwrap_or_default();
                                p.ask(
                                    format!("Remove {name}"),
                                    format!("Remove {name} from this board? Its projects and agents stay on that host."),
                                    "Remove from board",
                                    true,
                                    hub,
                                    "hub.hosts.remove",
                                    json!({"id": id}),
                                    cx,
                                )
                            });
                        }
                    })
                    .into_any_element(),
            );
        }
        div()
            .relative()
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .attr("class", "rounded-xl border border-line")
                    .attr("data-host", host.id.clone()),
            ))
            .rounded(px(12.))
            .border_1()
            .border_color(theme::line())
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(16.))
            .py(px(12.))
            .child(huntaway_widgets::icon(Icon::Server, 15., theme::muted()))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(name)
                    .child(super::parts::facts(facts))
                    .children(self.host_version_line(board, host, 2., cx))
                    .children(
                        rename_action
                            .error
                            .map(|e| error_line(format!("Couldn't rename it: {e}")).mt(px(4.))),
                    )
                    .children(self.role_field(board, host, cx))
                    .children(self.mesh_toggle(host, cx))
                    .children(self.uplink_toggle(host, cx)),
            )
            .children(buttons)
            .into_any_element()
    }

    fn start_rename(&mut self, id: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.local.renaming = Some(id.to_string());
        let key = format!("rename-{id}");
        self.inputs.remove(&key);
        let input = self.input(&key, window, cx, |i| {
            let mut style = InputStyle::field();
            style.height = Some(px(28.));
            i.with_style(style)
                .with_text(name)
                .with_keys(huntaway_editor::Keys {
                    escape: huntaway_editor::EnterKey::Emit,
                    ..huntaway_editor::Keys::field()
                })
        });
        let (id, was) = (id.to_string(), name.to_string());
        cx.subscribe(
            &input,
            move |p: &mut SettingsPage, input, e: &InputEvent, cx| match e {
                InputEvent::Submit(_) | InputEvent::Blurred => {
                    let to = input.read(cx).text().trim().to_string();
                    p.local.renaming = None;
                    if to.is_empty() || to == was {
                        cx.notify();
                        return;
                    }
                    let hub = p.client.board().get().local_host_id.unwrap_or_default();
                    p.mutate(
                        &format!("rename-{id}"),
                        &hub,
                        "hub.hosts.update",
                        json!({"id": id, "name": to}),
                        |_, _, _| {},
                        cx,
                    );
                }
                InputEvent::Escape => {
                    p.local.renaming = None;
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    /// What a host is for (`RoleField`), set on the host itself.
    fn role_field(
        &mut self,
        board: &Board,
        host: &Host,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !host.connected {
            return None;
        }
        let role = role_of(board, host);
        let reachable = board.host_settings.contains_key(&host.id);
        let action = self.action(&format!("role-{}", host.id));
        let this = cx.entity().downgrade();
        let id = host.id.clone();
        let value = role;
        Some(
            div()
                .mt(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_px(12.5)
                .child(div().text_color(theme::muted()).child(huntaway_a11y::text("For")))
                .child(if reachable {
                    Select::new(
                        SharedString::from(format!("role-{id}")),
                        value,
                        vec![
                            SelectOption::new("projects", "Projects"),
                            SelectOption::new("access", "Access only"),
                        ],
                    )
                    .aria_label(format!("What {} is for", host.name))
                    .disabled(action.busy)
                    .map(super::parts::small_select_style)
                    .on_change(move |v, _, cx| {
                        let role = if v.as_ref() == "access" { "access" } else { "projects" };
                        let id = id.clone();
                        let _ = this.update(cx, |p, cx| {
                            p.mutate(
                                &format!("role-{id}"),
                                &id,
                                "host.updateSettings",
                                json!({"patch": {"role": role}}),
                                |_, _, _| {},
                                cx,
                            )
                        });
                    })
                    .into_any_element()
                } else {
                    div()
                        .child(if role == "access" { "Access only" } else { "Projects" })
                        .into_any_element()
                })
                .child(Help::new(SharedString::from(format!("help-role-{}", host.id)), "What this host is for").children(
                    help_text(&[
                        "A host for projects holds projects and runs their agents. A host for access only is a way \
                         in to the board, like a public hub: it isn't offered for new projects. With settings sync \
                         on, its settings, skills and MCP servers are kept the same as the other hosts' either way.",
                    ]),
                ))
                .children(action.error.map(error_line))
                .into_any_element(),
        )
    }

    fn hub_update(&mut self, name: &str, payload: Value, cx: &mut Context<Self>) {
        let hub = self.client.board().get().local_host_id.unwrap_or_default();
        self.mutate(name, &hub, "hub.hosts.update", payload, |_, _, _| {}, cx);
    }

    /// The link's Mesh switch (`MeshToggle`).
    fn mesh_toggle(&mut self, host: &Host, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mesh = host.mesh?;
        let name = format!("mesh-{}", host.id);
        let action = self.action(&name);
        let this = cx.entity().downgrade();
        let id = host.id.clone();
        let label = format!("Let {} reach this board", host.name);
        let mut help = vec![format!(
            "On, {n}'s board shows this host and the hosts it reaches, and their projects, as this board shows {n}'s, \
             and settings sync (skills and MCP servers too) reaches the hosts beyond it. Off, only this host reaches \
             {n}.",
            n = host.name
        )];
        if host.mode == "inbound" {
            help.push(format!(
                "{n} dials in with the hub token, which any host given it holds, so a host that dials in for the first \
                 time starts with this off, and any host given that token could claim to be {n} while it is away. \
                 Off, settings don't sync with {n} either, nor through it.",
                n = host.name
            ));
        }
        Some(
            div()
                .mt(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(toggle_field(
                    Toggle::new(SharedString::from(name.clone()), mesh, label.clone()).on_change(
                        move |on, _, cx| {
                            let _ = this.update(cx, |p, cx| {
                                if !p.action(&name).busy {
                                    p.hub_update(&name, json!({"id": id, "mesh": on}), cx)
                                }
                            });
                        },
                    ),
                    Help::new(SharedString::from(format!("help-mesh-{}", host.id)), label)
                        .children(
                            help.into_iter()
                                .map(|h| div().child(huntaway_a11y::text(h)).into_any_element()),
                        ),
                ))
                .children(action.error.map(error_line))
                .into_any_element(),
        )
    }

    /// Whether a linked host's agents can use this board's tools (`UplinkToggle`).
    fn uplink_toggle(&mut self, host: &Host, cx: &mut Context<Self>) -> Option<AnyElement> {
        if host.local
            || matches!(host.mode.as_str(), "mesh" | "reverse" | "hub")
            || !(host.uplink || host.connected)
        {
            return None;
        }
        let name = format!("uplink-{}", host.id);
        let action = self.action(&name);
        let this = cx.entity().downgrade();
        let id = host.id.clone();
        let mut help = vec![format!(
            "Agents on {}, in the profiles whose assistant runs there, can list, read, create and change this board's \
             projects and tasks (and its other hosts'), with the access that profile has here. Off, they only see \
             their own host's board and the hosts it links.",
            host.name
        )];
        if host.mode == "inbound" {
            help.push(format!(
                "{} dials in to this board, which knows it only by the id it gives with the hub token: any host given \
                 that token could claim to be it. A host linked over SSH or by URL can't be stood in for.",
                host.name
            ));
        }
        Some(
            div()
                .mt(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(toggle_field(
                    Toggle::new(SharedString::from(name.clone()), host.uplink, "Let this host's agents use this board")
                        .on_change(move |on, _, cx| {
                            let _ = this.update(cx, |p, cx| {
                                if !p.action(&name).busy {
                                    p.hub_update(&name, json!({"id": id, "uplink": on}), cx)
                                }
                            });
                        }),
                    Help::new(
                        SharedString::from(format!("help-uplink-{}", host.id)),
                        "Let this host's agents use this board",
                    )
                    .children(help.into_iter().map(|h| div().child(huntaway_a11y::text(h)).into_any_element())),
                ))
                .when(host.uplink && host.mode == "inbound", |d| {
                    d.child(
                        div()
                            .text_px(11.5)
                            .text_color(theme::alpha(tw::amber_200(), 0.9))
                            .child(huntaway_a11y::text("It dials in, so any host given the hub token could claim to be it.")),
                    )
                })
                .children(action.error.map(error_line))
                .into_any_element(),
        )
    }

    /// Hosts found on the LAN and Tailscale that aren't on this board yet (`NearbyHosts`).
    fn nearby_hosts(&mut self, board: &Board, cx: &mut Context<Self>) -> AnyElement {
        let hub = board.local_host_id.clone();
        let state = hub.as_ref().map(|h| {
            self.query(
                h,
                "hub.hosts.discover",
                Value::Null,
                QueryOptions::default(),
                cx,
            )
        });
        let found = state
            .as_ref()
            .and_then(|s| s.value.clone())
            .and_then(Result::ok);
        let err = state
            .as_ref()
            .and_then(|s| s.value.clone())
            .and_then(|r| r.err())
            .map(|e| e.to_string());
        let busy = state.as_ref().is_some_and(|s| s.waiting);
        let unlinked: Vec<Value> = found
            .as_ref()
            .and_then(|f| f["hosts"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|d| {
                d["linked"].as_bool() != Some(true)
                    && !board.hosts.iter().any(|h| {
                        d["host_id"].as_str().is_some_and(|id| id == h.id)
                            || h.url.as_deref() == d["url"].as_str()
                    })
            })
            .collect();
        let tailscale = found
            .as_ref()
            .is_some_and(|f| f["tailscale"].as_bool() == Some(true));
        let place = if tailscale {
            "on this network or Tailscale"
        } else {
            "on this network"
        };
        let this = cx.entity().downgrade();
        card()
            .px(px(16.))
            .py(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(huntaway_widgets::icon(Icon::Radar, 14., theme::muted()))
                    .child(div().text_px(12.5).medium().child(huntaway_a11y::text("Nearby hosts")))
                    .child(
                        div().mr_auto().child(Help::new("help-nearby", "Nearby hosts").child(help_code(&[
                            (
                                false,
                                &format!(
                                    "Hosts found {place}, or linked from the hosts linked here, that aren't on this \
                                     board yet. A host answers when it listens beyond localhost (not "
                                ),
                            ),
                            (true, "--host 127.0.0.1"),
                            (false, "); on Tailscale, one on its default port is found whatever its version."),
                        ]))),
                    )
                    .child(
                        Button::new("search-again")
                            .small()
                            .ghost()
                            .disabled(busy)
                            .title("Search again")
                            .map(|b| {
                                if busy {
                                    b.child(huntaway_widgets::loading::spinner(12., theme::muted()))
                                } else {
                                    b.icon(Icon::RefreshCw, 12.)
                                }
                            })
                            .label(if busy { "Searching…" } else { "Search again" })
                            .on_click({
                                let this = this.clone();
                                move |_, _, cx| {
                                    let _ = this.update(cx, |p, cx| {
                                        if let Some(h) = p.client.board().get().local_host_id {
                                            p.refresh(&h, "hub.hosts.discover");
                                        }
                                        cx.notify();
                                    });
                                }
                            }),
                    ),
            )
            .map(|d| {
                if let Some(e) = err {
                    d.child(error_line(format!("Couldn't search: {e}")).mt(px(4.)))
                } else if found.is_some() && unlinked.is_empty() {
                    d.child(
                        div().mt(px(4.)).text_px(11.5).text_color(theme::faint()).child(huntaway_a11y::text(format!(
                            "No other hosts found {place}, or linked from the hosts linked here."
                        ))),
                    )
                } else {
                    d.child(div().mt(px(8.)).flex().flex_col().gap(px(6.)).children(unlinked.iter().map(|h| {
                        let via = match h["via"].as_str() {
                            Some("mesh") => format!("Linked from {}", h["through"].as_str().unwrap_or("a linked host")),
                            Some("tailscale") => "Tailscale".into(),
                            _ => "LAN".into(),
                        };
                        let mut line = format!("{via} · {}", h["url"].as_str().unwrap_or_default());
                        if let Some(v) = h["version"].as_str() {
                            line.push_str(&format!(" · v{v}"));
                        }
                        let name = h["name"].as_str().unwrap_or_default().to_string();
                        div()
                            .relative()
                            .child(huntaway_a11y::open(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .rounded(px(8.))
                            .bg(theme::panel())
                            .px(px(12.))
                            .py(px(8.))
                            .child(
                                div()
                                    .relative()
                                    .child(huntaway_a11y::open(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)))
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_px(12.5)
                                            .medium()
                                            .child(name.clone())
                                            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).text(name)),
                                    )
                                    .child(super::parts::facts(line)),
                            )
                            .child({
                                let url = h["url"].as_str().unwrap_or_default().to_string();
                                let this = this.clone();
                                Button::new(SharedString::from(format!("link-{}", h["url"]))).small().label("Link").on_click(
                                    move |_, window, cx| {
                                        let url = url.clone();
                                        let _ = this.update(cx, |p, cx| p.open_add_host(Some(url), window, cx));
                                    },
                                )
                            })
                    })))
                }
            })
            .into_any_element()
    }

    /// A board that can't run agents picks which host runs its scratch tasks (`ScratchHostRow`).
    fn scratch_host_row(&mut self, board: &Board, cx: &mut Context<Self>) -> Option<AnyElement> {
        let local = board.hosts.iter().find(|h| h.local)?;
        let hosts: Vec<_> = board
            .hosts
            .iter()
            .filter(|h| !h.local && can_run_agents(h))
            .collect();
        if can_run_agents(local) || hosts.is_empty() {
            return None;
        }
        let picked = board
            .host_settings
            .get(&local.id)
            .and_then(|s| s.scratch_host.clone())
            .unwrap_or_default();
        let mut options = vec![SelectOption::new("", "Automatic (first available host)")];
        options.extend(
            hosts
                .iter()
                .map(|h| SelectOption::new(h.id.clone(), h.name.clone())),
        );
        if !picked.is_empty() && !hosts.iter().any(|h| h.id == picked) {
            options.push(SelectOption::new(picked.clone(), "Unavailable host"));
        }
        let err = self.action("scratch-host").error;
        let this = cx.entity().downgrade();
        let local_id = local.id.clone();
        Some(
            card()
                .px(px(16.))
                .py(px(12.))
                .child(
                    Field::new("Scratch task host")
                        .help(Help::new("help-scratch", "Scratch task host").children(help_text(&[
                            "This board can't run agents, so new scratch tasks (which are in no project) run on this \
                             host.",
                        ])))
                        .child(Select::new("scratch-host", picked, options).map(super::parts::select_style).on_change(
                            move |v, _, cx| {
                                let id = v.to_string();
                                let local_id = local_id.clone();
                                let _ = this.update(cx, |p, cx| {
                                    p.mutate(
                                        "scratch-host",
                                        &local_id,
                                        "host.updateSettings",
                                        json!({"patch": {"scratch_host": if id.is_empty() { Value::Null } else { id.into() }}}),
                                        |_, _, _| {},
                                        cx,
                                    )
                                });
                            },
                        )),
                )
                .children(err.map(|e| error_line(e).mt(px(8.))))
                .into_any_element(),
        )
    }
}

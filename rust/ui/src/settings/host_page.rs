//! A host's page (HostPage.tsx, `/hosts/<id>`): its version and what it can do, its agent defaults
//! (hosts/AgentDefaults.tsx), settings sync (hosts/SettingsSync.tsx), agent configs and profiles on it, terminal tools
//! (hosts/TerminalTools.tsx), SOCKS proxy (hosts/SocksProxy.tsx), this host's server or a linked one's (releases.rs), its
//! systemd service and computer use (host_service.rs), its Spaces (HostSpaces.tsx: `crate::spaces`), and taking a linked
//! host off the board.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_editor::{InputEvent, InputStyle};
use huntaway_protocol::host::Host;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Field, IconButton, Toggle};
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::window_controls;
use serde_json::{Value, json};

use super::hosts::status_of;
use super::parts::{Para, Rich, can_run_agents, card, dot, error_line, time_ago};
use super::{SettingsPage, View, header};

pub const MODEL_ALIASES: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// The permission modes but the default (`PERMISSION_MODES`): id, label.
pub const PERMISSION_MODES: [(&str, &str); 5] = [
    ("acceptEdits", "Accept edits"),
    ("auto", "Auto"),
    ("plan", "Plan"),
    ("dontAsk", "Don't ask"),
    ("bypassPermissions", "Bypass"),
];

fn mode_label(m: &str) -> &str {
    match m {
        "local" => "this hub's own host",
        "outbound" => "linked by URL",
        "inbound" => "dials in",
        "ssh" => "over SSH",
        m => m,
    }
}

/// A section of the page: its heading and the line under it (`text-[13px] font-semibold`, `mb-1`).
fn section(title: &str, about: Option<Para>, body: AnyElement) -> AnyElement {
    section_box()
        .child(section_title(title))
        .children(about.map(|a| div().mb(px(12.)).child(a)))
        .child(body)
        .into_any_element()
}

/// A section's heading: 13px semibold on Chromium's 19.5px line, 4px over what follows.
pub fn section_title(title: &str) -> gpui::Div {
    div()
        .relative()
        // Its text is the node's own (a span in it would be what `h2:text-is(…)` finds, not the heading).
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Heading(2)).text(title.to_string()),
        ))
        .mb(px(4.))
        .h(px(19.5))
        .text_px(13.)
        .semibold()
        .child(title.to_string())
}

/// A `<section>` of the page, holding its heading and what's under it.
pub fn section_box() -> gpui::Div {
    div()
        .relative()
        .child(huntaway_a11y::open(huntaway_a11y::Node::new(
            huntaway_a11y::Role::Region,
        )))
}

/// The muted paragraph under a section's heading.
pub fn about(text: &str) -> Para {
    Para::new(text.to_string(), theme::muted(), 12.5, 18.75)
}

/// A synced setting's name as the user knows it (`syncLabel`).
pub fn sync_label(name: &str) -> String {
    let parts: Vec<&str> = name.split('/').collect();
    let decode =
        |s: &str| huntaway_client::route::decode_component(s).unwrap_or_else(|| s.to_string());
    let words = parts.last().copied().unwrap_or("").replace('_', " ");
    match parts.as_slice() {
        ["profile", p, last] => {
            if *last == "exists" {
                format!("{}: on this board", decode(p))
            } else {
                format!("{}: {words}", decode(p))
            }
        }
        ["config", c, _] => format!("{} config: {words}", decode(c)),
        ["skill", s] => format!("Skill {}", decode(s)),
        ["mcp_server", s] => format!("MCP server {}", decode(s)),
        ["skill_source", s] => {
            format!("Skill source {}", decode(s).split('|').next().unwrap_or(""))
        }
        _ => {
            let mut c = words.chars();
            c.next().map_or(String::new(), |f| {
                f.to_uppercase().collect::<String>() + c.as_str()
            })
        }
    }
}

/// A synced setting's value, short enough for a line (`syncValue`).
pub fn sync_value(v: &Value) -> String {
    let text = match v {
        Value::Null => return "not set".into(),
        Value::String(s) if s.is_empty() => return "not set".into(),
        Value::Bool(true) => return "on".into(),
        Value::Bool(false) => return "off".into(),
        Value::String(s) => s.clone(),
        Value::Array(a) if a.iter().all(Value::is_string) => {
            if a.is_empty() {
                "none".into()
            } else {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        v => v.to_string(),
    };
    if text.chars().count() > 80 {
        format!("{}…", text.chars().take(77).collect::<String>())
    } else {
        text
    }
}

impl SettingsPage {
    pub(super) fn render_host_page(
        &mut self,
        host_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let board = self.client.board().get();
        let Some(host) = board
            .hosts
            .iter()
            .find(|h| h.id == host_id)
            .map(|h| (**h).clone())
        else {
            return div()
                .p(px(32.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text("Host not found."))
                .into_any_element();
        };
        let this = cx.entity().downgrade();
        let back = |id: &'static str| {
            let this = this.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    p.go(
                        View::Settings {
                            tab: Some("hosts".into()),
                        },
                        false,
                        cx,
                    );
                });
                let _ = id;
            }
        };
        let (_, color) = status_of(&host);
        let head = header(
            window,
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(IconButton::new("host-back", Icon::ChevronLeft, 16.).on_click(back("icon")))
                .child(
                    div()
                        .id("host-settings-link")
                        .text_px(12.5)
                        .text_color(theme::muted())
                        .hover(|s| s.text_color(theme::fg()))
                        .child(huntaway_a11y::text("Settings"))
                        .on_click(back("link"))
                        .child(window_controls::no_drag()),
                )
                .child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("/")),
                )
                .child(huntaway_widgets::icon(Icon::Server, 14., theme::muted()))
                .child(
                    div()
                        .text_px(14.)
                        .semibold()
                        .child(huntaway_a11y::text(host.name.clone())),
                )
                .child(dot(
                    6.,
                    if host.connected {
                        color
                    } else {
                        theme::tw::red_400().into()
                    },
                )),
        )
        .gap(px(8.))
        .px(px(12.))
        .children(window_controls::bar_end(12.));
        let agents = can_run_agents(&host);
        let mut info = mode_label(&host.mode).to_string();
        if let Some(u) = &host.url {
            info.push_str(&format!(" · {u}"));
        }
        if !host.connected
            && let Some(s) = &host.last_seen
        {
            info.push_str(&format!(" · offline, last seen {}", time_ago(s)));
        }
        let mut sections: Vec<AnyElement> = vec![
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .text_px(12.5)
                .text_color(theme::muted())
                .child(div().h(px(18.75)).child(huntaway_a11y::text(info)))
                .children(self.host_version_line(&board, &host, 0., cx))
                .when(host.connected && !agents, |d| {
                    d.child(about(
                        "Board only: this host can't run agents (no claude or ia-shim). New projects go on hosts that can.",
                    ))
                })
                .into_any_element(),
        ];
        if !host.connected {
            sections.push(
                div()
                    .text_px(13.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(
                        "This host is offline. Its settings can be changed once it reconnects.",
                    ))
                    .into_any_element(),
            );
        } else {
            if agents && let Some(row) = self.agent_defaults(&board, &host, window, cx) {
                sections.push(section(
                    "Agent defaults",
                    Some(about("For every agent on this host. A model set on a thread, project or profile, an effort set on a \
                         thread, or a permission mode set on a thread or project, takes precedence.")),
                    row,
                ));
            }
            if host.capabilities.iter().any(|c| c == "settings_sync") {
                let row = self.settings_sync(&board, &host, cx);
                sections.push(section(
                    "Settings sync",
                    Some(about("On unless switched off: the board's settings are the same on every host, whichever one you \
                         use. The agent defaults, terminal tools, experiments, global skills, MCP servers and skill \
                         sources, the profiles themselves with their settings, skill switches and approvals, and agent \
                         configs' options sync; profiles and configs are matched by name. A profile removed elsewhere \
                         stays on a host where it still has projects or tasks. Folders, logins, tokens, links and the \
                         SOCKS proxy stay each host's own.")),
                    row,
                ));
            }
            if agents {
                let can_copy = board.hosts.len() > 1;
                sections.push(self.host_configs(&board, &host.id, can_copy, window, cx));
                sections.push(self.host_profiles(&board, &host.id, cx));
            }
            if let Some(row) = self.terminal_tools(&board, &host, window, cx) {
                sections.push(section(
                    "Terminal tools",
                    Some(about("TUI programs or scripts to open from a task, next to its Terminal tab. Each runs in its own tmux \
                         session in the task's worktree, through your login shell, and keeps running while the board is \
                         open; a couple of minutes after the last board showing it closes, it ends.")),
                    row,
                ));
            }
            if let Some(row) = self.socks_proxy(&board, &host, window, cx) {
                sections.push(row);
            }
            if let Some(t) = self.host_telemetry(&host.id, window, cx) {
                sections.push(t);
            }
            if host.local {
                sections.push(self.render_server(&board, true, window, cx));
            } else {
                sections.push(self.remote_server(&host.id, window, cx));
            }
            sections.extend(self.host_service(&host.id, cx));
            if agents {
                sections.extend(self.host_desktop(&host.id, window, cx));
            }
            // G5.5: the host's Spaces (HostSpaces.tsx), last.
            sections.extend(self.host_spaces(&host, window, cx));
        }
        if !host.local {
            let (this, id, name) = (this.clone(), host.id.clone(), host.name.clone());
            sections.push(section(
                "Remove",
                None,
                card()
                    .mt(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(16.))
                    .py(px(12.))
                    .text_px(12.5)
                    .text_color(theme::muted())
                    .child(div().flex_1().child(
                        huntaway_a11y::text("Take this host off the board. Its projects, threads and agents stay on the host."),
                    ))
                    .child(
                        Button::new("remove-host")
                            .small()
                            .danger()
                            .icon(Icon::Trash2, 12.)
                            .label("Remove from board")
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |p, cx| {
                                    let hub = p.client.board().get().local_host_id.unwrap_or_default();
                                    p.ask_then(
                                        format!("Remove {name}"),
                                        format!(
                                            "Remove {name} from this board? Its projects, threads and agents stay on that host."
                                        ),
                                        "Remove from board",
                                        true,
                                        hub,
                                        "hub.hosts.remove",
                                        json!({"id": id}),
                                        |p, cx| {
                                            p.go(super::View::Settings { tab: Some("hosts".into()) }, true, cx)
                                        },
                                        cx,
                                    )
                                });
                            }),
                    )
                    .into_any_element(),
            ));
        }
        huntaway_widgets::text::page(div())
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::bg())
            .child(head)
            .child(
                div()
                    .id("host-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .mx_auto()
                            .max_w(px(672.))
                            .p(px(24.))
                            .flex()
                            .flex_col()
                            .gap(px(32.))
                            .children(sections),
                    ),
            )
            .into_any_element()
    }

    /// The host's agent defaults (`AgentDefaultsRow`): model, effort and permission mode, saved as they're picked.
    pub(super) fn agent_defaults(
        &mut self,
        board: &Board,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = board.host_settings.get(&host.id)?.clone();
        let name = format!("defaults-{}", host.id);
        let err = self.action(&name).error;
        let model = settings.default_model.clone().unwrap_or_default();
        let custom = self.local.typing_model
            || (!model.is_empty() && !MODEL_ALIASES.contains(&model.as_str()));
        let this = cx.entity().downgrade();
        let save = {
            let (this, host, name) = (this.clone(), host.id.clone(), name.clone());
            move |patch: Value, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        &name,
                        &host,
                        "host.updateSettings",
                        json!({"patch": patch}),
                        |_, _, _| {},
                        cx,
                    )
                });
            }
        };
        let select = |id: String, value: String, options: Vec<SelectOption>| {
            Select::new(SharedString::from(id), value, options).map(super::parts::select_style)
        };
        let model_field: AnyElement = if custom {
            let key = format!("model-{}-{model}", host.id);
            let fresh = !self.inputs.contains_key(&key);
            let input = self.input(&key, window, cx, |i| {
                let mut style = InputStyle::field();
                style.font_family = theme::MONO.into();
                i.with_style(style)
                    .with_text(&model)
                    .with_placeholder("model id, e.g. claude-opus-5-5")
            });
            if fresh {
                let (host, name, was) = (host.id.clone(), name.clone(), model.clone());
                cx.subscribe_in(
                    &input,
                    window,
                    move |p: &mut SettingsPage, input, e: &InputEvent, window, cx| match e {
                        InputEvent::Submit(_) => window.blur(cx),
                        InputEvent::Blurred => {
                            let v = input.read(cx).text().trim().to_string();
                            p.local.typing_model = false;
                            // One typed next is another field.
                            p.inputs.remove(&key);
                            if v != was {
                                let v = if v.is_empty() { Value::Null } else { v.into() };
                                p.mutate(
                                    &name,
                                    &host,
                                    "host.updateSettings",
                                    json!({"patch": {"default_model": v}}),
                                    |_, _, _| {},
                                    cx,
                                );
                            }
                            cx.notify();
                        }
                        _ => {}
                    },
                )
                .detach();
                if self.local.typing_model {
                    input.update(cx, |i, cx| i.focus(window, cx));
                }
            }
            input.into_any_element()
        } else {
            let mut options = vec![SelectOption::new("", "Claude's default")];
            options.extend(MODEL_ALIASES.iter().map(|m| {
                let mut c = m.chars();
                let cap = c
                    .next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default();
                SelectOption::new(*m, format!("{cap} (latest)"))
            }));
            options.push(SelectOption::new("__custom", "Specific model…"));
            let (save, this) = (save.clone(), this.clone());
            select(format!("model-{}", host.id), model.clone(), options)
                .on_change(move |v, _, cx| {
                    if v.as_ref() == "__custom" {
                        let _ = this.update(cx, |p, cx| {
                            p.local.typing_model = true;
                            cx.notify();
                        });
                    } else {
                        save(json!({"default_model": if v.is_empty() { Value::Null } else { v.to_string().into() }}), cx);
                    }
                })
                .into_any_element()
        };
        let effort = settings
            .default_effort
            .and_then(|e| serde_json::to_value(e).ok())
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        let mode = settings
            .default_permission_mode
            .and_then(|e| serde_json::to_value(e).ok())
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        let mut efforts = vec![SelectOption::new("", "Claude's default")];
        efforts.extend(EFFORTS.iter().map(|e| SelectOption::new(*e, *e)));
        let mut modes = vec![SelectOption::new("", "Ask (default)")];
        modes.extend(
            PERMISSION_MODES
                .iter()
                .map(|(id, l)| SelectOption::new(*id, *l)),
        );
        let (save_e, save_m) = (save.clone(), save);
        Some(
            card()
                .px(px(16.))
                .py(px(12.))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(Field::new("Model").child(model_field)))
                        .child(div().flex_1().min_w_0().child(Field::new("Effort").child(
                            select(format!("effort-{}", host.id), effort, efforts).on_change(move |v, _, cx| {
                                save_e(json!({"default_effort": if v.is_empty() { Value::Null } else { v.to_string().into() }}), cx)
                            }),
                        )))
                        .child(div().flex_1().min_w_0().child(Field::new("Permission mode").child(
                            select(format!("mode-{}", host.id), mode, modes).on_change(move |v, _, cx| {
                                save_m(
                                    json!({"default_permission_mode": if v.is_empty() { Value::Null } else { v.to_string().into() }}),
                                    cx,
                                )
                            }),
                        ))),
                )
                .children(err.map(|e| error_line(e).mt(px(8.))))
                .into_any_element(),
        )
    }

    /// Whether a host keeps its settings the same as the board's other hosts, and the values overwritten
    /// (`SettingsSyncRow`).
    fn settings_sync(&mut self, board: &Board, host: &Host, cx: &mut Context<Self>) -> AnyElement {
        let state = self.query(
            &host.id,
            "settingsSync.get",
            Value::Null,
            QueryOptions::default(),
            cx,
        );
        let name = format!("sync-{}", host.id);
        let action = self.action(&name);
        let err = action.error.clone().or_else(|| {
            state
                .value
                .clone()
                .and_then(|r| r.err())
                .map(|e| e.to_string())
        });
        let Some(sync) = state.value.clone().and_then(Result::ok) else {
            return err.map_or_else(
                || div().into_any_element(),
                |e| error_line(e).into_any_element(),
            );
        };
        let enabled = sync["enabled"].as_bool() == Some(true);
        let this = cx.entity().downgrade();
        let run = {
            let (this, host, name) = (this.clone(), host.id.clone(), name.clone());
            move |method: &'static str, payload: Value, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    let h = host.clone();
                    p.mutate(
                        &name,
                        &host,
                        method,
                        payload,
                        move |p, _, _| p.client.invalidate(&h, &["settingsSync"]),
                        cx,
                    )
                });
            }
        };
        let host_name = |id: &str| {
            board
                .hosts
                .iter()
                .find(|h| h.id == id)
                .map_or("another host".to_string(), |h| h.name.clone())
        };
        let lost: Vec<Value> = sync["entries"]
            .as_array()
            .map(|e| {
                e.iter()
                    .filter(|x| x["lost"].as_array().is_some_and(|l| !l.is_empty()))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let toggle = {
            let run = run.clone();
            Toggle::new(
                SharedString::from(format!("sync-toggle-{}", host.id)),
                enabled,
                "Sync this host's settings",
            )
            .on_change(move |on, _, cx| {
                run(
                    "host.updateSettings",
                    json!({"patch": {"settings_sync": on}}),
                    cx,
                )
            })
        };
        card()
            .px(px(16.))
            .py(px(12.))
            .child(toggle)
            .child(div().mt(px(4.)).child(Para::new(if enabled {
                "A setting changed here goes to the other hosts, and theirs come here. If two hosts change the same setting while one is disconnected, the later change wins and the other value is listed below."
            } else {
                "Off: this host keeps its own settings while the rest of the board shares theirs. Turned on again, it takes the board's values where they differ, and its own are listed here to use instead."
            }, theme::faint(), 12., 18.)))
            .when(enabled && !lost.is_empty(), |d| {
                d.child(
                    div()
                        .mt(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(div().text_px(12.5).medium().child(huntaway_a11y::text("Overwritten values")))
                        .children(lost.iter().map(|e| {
                            let ename = e["name"].as_str().unwrap_or_default().to_string();
                            let keep = {
                                let (run, n) = (run.clone(), ename.clone());
                                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                                    run("settingsSync.resolve", json!({"name": n}), cx)
                                }
                            };
                            div()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(theme::line())
                                .px(px(12.))
                                .py(px(8.))
                                .text_px(12.5)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(12.))
                                        .child(
                                            div().min_w_0().child(
                                                Rich::new()
                                                    .sans(&sync_label(&ename), theme::fg())
                                                    .sans(" is ", theme::muted())
                                                    .mono(&sync_value(&e["value"]), theme::fg())
                                                    .sans(
                                                        &format!(", set on {}", host_name(e["changed_by"].as_str().unwrap_or(""))),
                                                        theme::muted(),
                                                    )
                                                    .build(),
                                            ),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!("keep-{ename}")))
                                                .disabled(action.busy)
                                                .title("Keep the value it has, and drop the others")
                                                .label("Keep")
                                                .on_click(keep),
                                        ),
                                )
                                .children(e["lost"].as_array().cloned().unwrap_or_default().into_iter().map(|l| {
                                    let (run, n, v) = (run.clone(), ename.clone(), l["value"].clone());
                                    let when = l["at"]
                                        .as_str()
                                        .map_or(" (from before it synced)".to_string(), |at| format!(" ({at})"));
                                    div()
                                        .mt(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(12.))
                                        .text_color(theme::muted())
                                        .child(
                                            div().min_w_0().truncate().child(
                                                Rich::new()
                                                    .sans(&format!("{} had ", host_name(l["by"].as_str().unwrap_or(""))), theme::muted())
                                                    .mono(&sync_value(&l["value"]), theme::fg())
                                                    .sans(&when, theme::muted())
                                                    .build(),
                                            ),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!("use-{n}-{}", l["by"])))
                                                .disabled(action.busy)
                                                .label("Use this")
                                                .on_click(move |_, _, cx| {
                                                    run("settingsSync.resolve", json!({"name": n, "value": v}), cx)
                                                }),
                                        )
                                }))
                        })),
                )
            })
            .children(err.map(|e| error_line(e).mt(px(8.))))
            .into_any_element()
    }

    /// TUI programs offered from every task's terminal on this host (`TerminalToolsRow`).
    fn terminal_tools(
        &mut self,
        board: &Board,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let settings = board.host_settings.get(&host.id)?;
        let saved: Vec<(String, String, String)> = settings
            .terminal_tools
            .iter()
            .map(|t| (t.id.clone(), t.name.clone(), t.command.clone()))
            .collect();
        let name = format!("tools-{}", host.id);
        let action = self.action(&name);
        let draft = self.local.terminal_draft.clone();
        let rows = draft.clone().unwrap_or(saved);
        let this = cx.entity().downgrade();
        let mut list: Vec<AnyElement> = Vec::new();
        if rows.is_empty() {
            list.push(
                div()
                    .text_px(12.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("No tools yet."))
                    .into_any_element(),
            );
        }
        for (i, (_, tname, command)) in rows.iter().enumerate() {
            let n = self.draft_input(
                &host.id,
                &format!("tool-name-{i}"),
                tname,
                "Name, e.g. git",
                false,
                (i, 1),
                window,
                cx,
            );
            let c = self.draft_input(
                &host.id,
                &format!("tool-command-{i}"),
                command,
                "Command, e.g. lazygit or ~/bin/review.sh",
                true,
                (i, 2),
                window,
                cx,
            );
            let this = this.clone();
            let rows2 = rows.clone();
            list.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(144.)).flex_none().child(n))
                    .child(div().min_w_0().flex_1().child(c))
                    .child(
                        IconButton::new(
                            SharedString::from(format!("tool-remove-{i}")),
                            Icon::Trash2,
                            13.,
                        )
                        .title("Remove")
                        .on_click(move |_, _, cx| {
                            let mut next = rows2.clone();
                            next.remove(i);
                            let _ = this.update(cx, |p, cx| p.set_terminal_draft(Some(next), cx));
                        }),
                    )
                    .into_any_element(),
            );
        }
        let (add, cancel, save) = (this.clone(), this.clone(), this.clone());
        let rows_add = rows.clone();
        let (host_id, save_name) = (host.id.clone(), name.clone());
        list.push(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .pt(px(4.))
                .child(Button::new("add-tool").small().ghost().icon(Icon::Plus, 13.).label("Add tool").on_click(move |_, _, cx| {
                    let mut next = rows_add.clone();
                    next.push((String::new(), String::new(), String::new()));
                    let _ = add.update(cx, |p, cx| p.set_terminal_draft(Some(next), cx));
                }))
                .when(draft.is_some(), |d| {
                    d.child(div().ml_auto().child(Button::new("tools-cancel").small().ghost().label("Cancel").on_click(
                        move |_, _, cx| {
                            let _ = cancel.update(cx, |p, cx| p.set_terminal_draft(None, cx));
                        },
                    )))
                    .child(Button::new("tools-save").small().primary().disabled(action.busy).label("Save").on_click(
                        move |_, _, cx| {
                            let _ = save.update(cx, |p, cx| {
                                let rows = p.local.terminal_draft.clone().unwrap_or_default();
                                let tools: Vec<Value> = rows
                                    .iter()
                                    .map(|(id, n, c)| json!({"id": id, "name": n.trim(), "command": c.trim()}))
                                    .filter(|t| t["name"] != "" || t["command"] != "")
                                    .collect();
                                p.mutate(
                                    &save_name,
                                    &host_id,
                                    "host.updateSettings",
                                    json!({"patch": {"terminal_tools": tools}}),
                                    |p, r, cx| {
                                        if r.is_ok() {
                                            p.set_terminal_draft(None, cx);
                                        }
                                    },
                                    cx,
                                )
                            });
                        },
                    ))
                })
                .into_any_element(),
        );
        if let Some(e) = action.error {
            list.push(error_line(e).into_any_element());
        }
        Some(
            card()
                .px(px(16.))
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(list)
                .into_any_element(),
        )
    }

    fn set_terminal_draft(
        &mut self,
        draft: Option<Vec<(String, String, String)>>,
        cx: &mut Context<Self>,
    ) {
        // The rows' fields are made again from the draft.
        self.inputs.retain(|k, _| !k.starts_with("tool-"));
        self.local.terminal_draft = draft;
        cx.notify();
    }

    /// A field of a terminal tool's row, which edits the draft (`part` 1 is its name, 2 its command).
    #[allow(clippy::too_many_arguments)]
    fn draft_input(
        &mut self,
        host_id: &str,
        key: &str,
        text: &str,
        placeholder: &'static str,
        mono: bool,
        (row, part): (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<huntaway_editor::TextInput> {
        let fresh = !self.inputs.contains_key(key);
        let input = self.input(key, window, cx, |i| {
            let mut style = InputStyle::field();
            if mono {
                style.font_family = theme::MONO.into();
            }
            i.with_style(style)
                .with_text(text)
                .with_placeholder(placeholder)
        });
        if fresh {
            let host_id = host_id.to_string();
            cx.subscribe(
                &input,
                move |p: &mut SettingsPage, input, e: &InputEvent, cx| {
                    if *e != InputEvent::Changed {
                        return;
                    }
                    let v = input.read(cx).text();
                    let board = p.client.board().get();
                    let saved = board
                        .host_settings
                        .get(&host_id)
                        .map(|s| {
                            s.terminal_tools
                                .iter()
                                .map(|t| (t.id.clone(), t.name.clone(), t.command.clone()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let mut rows = p.local.terminal_draft.clone().unwrap_or(saved);
                    if let Some(r) = rows.get_mut(row) {
                        if part == 1 {
                            r.1 = v;
                        } else {
                            r.2 = v;
                        }
                    }
                    p.local.terminal_draft = Some(rows);
                    cx.notify();
                },
            )
            .detach();
        } else {
            input.update(cx, |i, cx| i.follow(text, cx));
        }
        input
    }

    /// The SOCKS proxy the host's preview checks and its tasks' browser go through (`SocksProxyRow`).
    fn socks_proxy(
        &mut self,
        board: &Board,
        host: &Host,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let saved = board
            .host_settings
            .get(&host.id)?
            .socks_proxy
            .clone()?
            .unwrap_or_default();
        let key = format!("socks-{}", host.id);
        let fresh = !self.inputs.contains_key(&key);
        let input = self.input(&key, window, cx, |i| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            i.with_style(style)
                .with_text(&saved)
                .with_aria_label("SOCKS proxy")
                .with_placeholder("socks5://127.0.0.1:1080")
        });
        input.update(cx, |i, cx| i.follow_unedited(&saved, cx));
        let name = format!("socks-save-{}", host.id);
        let save = {
            let (host, name, input) = (host.id.clone(), name.clone(), input.clone());
            move |p: &mut SettingsPage, cx: &mut Context<SettingsPage>| {
                let v = input.read(cx).text().trim().to_string();
                let input = input.clone();
                p.mutate(
                    &name,
                    &host,
                    "host.updateSettings",
                    json!({"patch": {"socks_proxy": if v.is_empty() { Value::Null } else { v.into() }}}),
                    move |_, r, cx| {
                        if let Ok(s) = r {
                            let stored = s["socks_proxy"].as_str().unwrap_or("").to_string();
                            input.update(cx, |i, cx| i.set_text(&stored, cx));
                        }
                    },
                    cx,
                )
            }
        };
        if fresh {
            let save = save.clone();
            cx.subscribe(
                &input,
                move |p: &mut SettingsPage, _, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Submit(_)) {
                        save(p, cx)
                    }
                },
            )
            .detach();
        }
        let changed = input.read(cx).text().trim() != saved;
        let action = self.action(&name);
        let this = cx.entity().downgrade();
        Some(
            section_box()
                .child(section_title("SOCKS proxy"))
                .child(
                    div().mb(px(12.)).child(
                        Rich::new()
                            .sans("For previews only reachable through a VPN or an SSH tunnel (", theme::muted())
                            .mono("ssh -D 1080 host", theme::fg())
                            .sans(
                                "): this host checks them, and its tasks' browser opens every page, through it. Pages on this machine don't go through it.",
                                theme::muted(),
                            )
                            .para(12.5, 18.75),
                    ),
                )
                .child(
                    card()
                        .px(px(16.))
                        .py(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().child(input))
                                .when(changed, |d| {
                                    d.child(Button::new("socks-save").small().disabled(action.busy).label("Save").on_click(
                                        move |_, _, cx| {
                                            let _ = this.update(cx, |p, cx| save(p, cx));
                                        },
                                    ))
                                }),
                        )
                        .children(action.error.map(error_line)),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_settings_are_named_as_the_user_knows_them() {
        assert_eq!(sync_label("profile/work/limit_wait"), "work: limit wait");
        assert_eq!(sync_label("profile/a%20b/exists"), "a b: on this board");
        assert_eq!(
            sync_label("config/main/show_usage"),
            "main config: show usage"
        );
        assert_eq!(sync_label("skill/deploy"), "Skill deploy");
        assert_eq!(
            sync_label("skill_source/https%3A%2F%2Fx|main"),
            "Skill source https://x"
        );
        assert_eq!(sync_label("default_model"), "Default model");
        assert_eq!(sync_value(&json!(null)), "not set");
        assert_eq!(sync_value(&json!(true)), "on");
        assert_eq!(sync_value(&json!(["a", "b"])), "a, b");
        assert_eq!(sync_value(&json!([])), "none");
        assert_eq!(sync_value(&json!({"a": 1})), "{\"a\":1}");
        assert_eq!(sync_value(&json!("x".repeat(90))).chars().count(), 78);
    }
}

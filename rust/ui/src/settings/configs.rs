//! Settings → Agent configs (ClaudeConfigs.tsx): every host's Claude Code, Codex and ACP agent configs shown together
//! by name, each with Show usage and Restart 5h window (`configs.update`), Edit (the config's form, `ConfigForm`) and
//! Delete; a host's own list for its page (`HostClaudeConfigs`); and the config picker of a profile's form
//! (`ConfigPicker`). Copy login is copy_login.rs's (hosts/CopyLoginModal.tsx).

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::Board;
use huntaway_editor::{InputStyle, TextInput};
use huntaway_protocol::domain::{Agent, AgentConfig};
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Checkbox, Field};
use huntaway_widgets::help::Help;
use huntaway_widgets::modal::{Modal, error_box, modal_footer};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Map, Value, json};

use super::parts::{Rich, can_run_agents, card, error_line, help_code, host_name, panel_heading};
use super::{Dialog, SettingsPage};

pub const ACP_DEFAULT_COMMAND: &str = "agy acp";

/// What a row's checkbox calls with its new state.
type OnCheck = Box<dyn Fn(bool, &mut Window, &mut App)>;

/// An agent as the pickers name it (`AgentInfo`): id, label, short, default folder, variable.
pub struct AgentInfo {
    pub id: Agent,
    pub wire: &'static str,
    pub label: &'static str,
    pub short: &'static str,
    pub dir: &'static str,
    pub env: &'static str,
}

pub const AGENTS: [AgentInfo; 3] = [
    AgentInfo {
        id: Agent::Claude,
        wire: "claude",
        label: "Claude Code",
        short: "Claude",
        dir: "~/.claude",
        env: "CLAUDE_CONFIG_DIR",
    },
    AgentInfo {
        id: Agent::Codex,
        wire: "codex",
        label: "Codex",
        short: "Codex",
        dir: "~/.codex",
        env: "CODEX_HOME",
    },
    AgentInfo {
        id: Agent::Acp,
        wire: "acp",
        label: "ACP agent (Antigravity)",
        short: "ACP",
        dir: "~/.gemini",
        env: "GEMINI_HOME",
    },
];

pub fn agent_info(a: Agent) -> &'static AgentInfo {
    AGENTS.iter().find(|i| i.id == a).unwrap_or(&AGENTS[0])
}

/// A config's directory, with its agent's default for a blank one.
pub fn config_dir(c: &AgentConfig) -> String {
    if c.config_dir.is_empty() {
        agent_info(c.agent).dir.to_string()
    } else {
        c.config_dir.clone()
    }
}

/// The proxy a Claude Code config's agents go through: its own, or the one its settings.json sets.
pub fn config_proxy(c: &AgentConfig) -> Option<String> {
    if c.agent != Agent::Claude {
        return None;
    }
    c.api_url
        .clone()
        .filter(|u| !u.is_empty())
        .or_else(|| c.settings_api_url.clone().filter(|u| !u.is_empty()))
}

/// What follows a config's name where its agent isn't Claude Code, e.g. " (Codex)".
pub fn agent_suffix(c: &AgentConfig) -> String {
    if c.agent == Agent::Claude {
        String::new()
    } else {
        format!(" ({})", agent_info(c.agent).short)
    }
}

/// Marks a config that runs Codex or an ACP agent, or one whose agents go through a proxy (`AgentBadge`).
pub fn agent_badge(c: &AgentConfig) -> Option<AnyElement> {
    let (label, title) = if let Some(proxy) = config_proxy(c) {
        let own = c.api_url.as_ref().is_some_and(|u| !u.is_empty());
        let how = if own {
            ""
        } else {
            " (set in its settings.json)"
        };
        ("Proxy", Some(format!("Its agents go through {proxy}{how}")))
    } else if c.agent == Agent::Claude {
        return None;
    } else {
        let runs = acp_command(c).map_or_else(
            || format!("{ACP_DEFAULT_COMMAND} (Google's Antigravity CLI)"),
            str::to_owned,
        );
        let title = (c.agent == Agent::Acp).then(|| format!("An ACP agent: runs {runs}"));
        (agent_info(c.agent).short, title)
    };
    let mut node = huntaway_a11y::Node::new(huntaway_a11y::Role::Text).text(label);
    if let Some(title) = &title {
        node = node.title(title.clone());
    }
    Some(
        div()
            .id("agent-badge")
            .when_some(title, |d, title| {
                d.tooltip(huntaway_widgets::tooltip::text(title))
            })
            .flex_none()
            .rounded(px(4.))
            .bg(theme::white(0.05))
            .px(px(4.))
            .py(px(1.))
            .text_px(10.5)
            .line_height(px(15.75))
            .text_color(theme::muted())
            .child(label)
            .a11y(node)
            .into_any_element(),
    )
}

/// An ACP config's command, unless it's blank (the default, `agy acp`).
fn acp_command(c: &AgentConfig) -> Option<&str> {
    let command = c.command.as_ref()?.as_deref()?.trim();
    (!command.is_empty()).then_some(command)
}

impl SettingsPage {
    pub(super) fn render_configs(
        &mut self,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let online: Vec<_> = board
            .hosts
            .iter()
            .filter(|h| can_run_agents(h))
            .cloned()
            .collect();
        let Some(first) = online
            .iter()
            .find(|h| h.local)
            .or(online.first())
            .map(|h| h.id.clone())
        else {
            return div().into_any_element();
        };
        let mut names: Vec<String> = Vec::new();
        for c in board.claude_configs.iter() {
            if !names.contains(&c.name) {
                names.push(c.name.clone());
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        let this = cx.entity().downgrade();
        let groups: Vec<AnyElement> = names
            .iter()
            .map(|name| {
                let rows: Vec<_> = board
                    .claude_configs
                    .iter()
                    .filter(|c| &c.name == name)
                    .cloned()
                    .collect();
                let missing: Vec<_> = online
                    .iter()
                    .filter(|h| !rows.iter().any(|c| *c.host_id == *h.id))
                    .collect();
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
                            .a11y(
                                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                                    .text(name.clone()),
                            ),
                    )
                    .children(rows.iter().map(|c| {
                        let label = host_name(board, &c.host_id);
                        self.config_row(board, &c.host_id, c, &label, online.len() > 1, window, cx)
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
                                    let (this, host, name) =
                                        (this.clone(), h.id.clone(), name.clone());
                                    div()
                                        .id(SharedString::from(format!("setup-{}-{name}", h.id)))
                                        .text_color(theme::accent())
                                        .hover(|s| s.underline())
                                        .child(huntaway_a11y::text(h.name.clone()))
                                        .on_click(move |_, window, cx| {
                                            let _ = this.update(cx, |p, cx| {
                                                p.open_config_form(
                                                    host.clone(),
                                                    None,
                                                    Some(name.clone()),
                                                    window,
                                                    cx,
                                                )
                                            });
                                        })
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let add = {
            let this = this.clone();
            Button::new("add-config")
                .small()
                .icon(Icon::Plus, 13.)
                .label("Add config")
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.open_config_form(first.clone(), None, None, window, cx)
                    });
                })
        };
        div()
            .child(panel_heading(
                "Agent configs",
                Some(
                    "The Claude Code, Codex and ACP agent logins on each host, for profiles and projects to pick from."
                        .into(),
                ),
                Some(vec![
                    div()
                        .child(huntaway_a11y::text(
                            "A config is a Claude Code, Codex or ACP agent config directory on a host, with its own \
                             login, settings and history. A thread's config decides which agent runs it.",
                        ))
                        .into_any_element(),
                    help_code(&[
                        (
                            false,
                            "An ACP agent is one that speaks the Agent Client Protocol: Google's Antigravity CLI (",
                        ),
                        (true, ACP_DEFAULT_COMMAND),
                        (false, ", for Gemini models) unless its config names another."),
                    ]),
                    div().child(huntaway_a11y::text("Configs with the same name on different hosts appear together.")).into_any_element(),
                ]),
                false,
                vec![add.into_any_element()],
            ))
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .children(groups)
                    .when(names.is_empty(), |d| {
                        d.child(
                            card()
                                .px(px(16.))
                                .py(px(12.))
                                .text_px(12.5)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("No agent configs yet.")),
                        )
                    }),
            )
            .into_any_element()
    }

    /// One host's configs, for its page (`HostClaudeConfigs`).
    pub(super) fn host_configs(
        &mut self,
        board: &Board,
        host: &str,
        can_copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let configs: Vec<_> = board
            .claude_configs
            .iter()
            .filter(|c| &*c.host_id == host)
            .cloned()
            .collect();
        let this = cx.entity().downgrade();
        let host_s = host.to_string();
        let n = configs.len();
        div()
            .child(
                div()
                    .mb(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_px(13.)
                            .semibold()
                            .child(huntaway_a11y::text("Agent configs on this host")),
                    )
                    .child(
                        Button::new("add-host-config")
                            .small()
                            .icon(Icon::Plus, 13.)
                            .label("Add config")
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |p, cx| {
                                    p.open_config_form(host_s.clone(), None, None, window, cx)
                                });
                            }),
                    ),
            )
            .child(
                card()
                    .children(configs.iter().enumerate().map(|(i, c)| {
                        div()
                            .when(i + 1 < n, |d| d.border_b_1().border_color(theme::line()))
                            .child(self.config_row(board, host, c, &c.name, can_copy, window, cx))
                    }))
                    .when(configs.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(16.))
                                .py(px(12.))
                                .text_px(12.5)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("No agent configs yet.")),
                        )
                    }),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn config_row(
        &mut self,
        board: &Board,
        host: &str,
        c: &AgentConfig,
        label: &str,
        can_copy: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let used_by: Vec<String> = board
            .profiles
            .iter()
            .filter(|p| &*p.host_id == host && p.claude_config_ids.contains(&c.id))
            .map(|p| p.name.clone())
            .collect();
        let acp = c.agent == Agent::Acp;
        // An ACP agent's login isn't copied, and of their plan limits only Antigravity's can be read (HE-150).
        let can_show_usage = !acp
            || huntaway_shared::acp::is_antigravity(
                "acp",
                c.command.as_ref().and_then(|c| c.as_deref()),
            );
        let can_restart = !acp && config_proxy(c).is_none();
        let usage_key = huntaway_client::board::merge::usage_key(host, &c.id);
        let no_window = board.usage.get(&usage_key).is_some_and(|u| {
            u.error.is_none() && !u.limits.is_empty() && !u.limits.iter().any(|l| l.id == "session")
        });
        let name = format!("config-{host}-{}", c.id);
        let err = self.action(&name).error;
        let this = cx.entity().downgrade();
        let set = |field: &'static str| {
            let (this, host, id, name) =
                (this.clone(), host.to_string(), c.id.clone(), name.clone());
            move |v: bool, _: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        &name,
                        &host,
                        "configs.update",
                        json!({"id": id, "patch": {field: v}}),
                        |_, _, _| {},
                        cx,
                    )
                });
            }
        };
        let mut line = Rich::new();
        if acp {
            line = line.mono(
                &format!("{} · ", acp_command(c).unwrap_or(ACP_DEFAULT_COMMAND)),
                theme::faint(),
            );
        }
        line = line.mono(&config_dir(c), theme::faint());
        if !used_by.is_empty() {
            line = line.sans(&format!(" · {}", used_by.join(", ")), theme::faint());
        }
        let check = |id: String,
                     checked: bool,
                     text: &'static str,
                     title: String,
                     color: gpui::Rgba,
                     f: OnCheck| {
            div()
                .id(SharedString::from(format!("{id}-label")))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_px(11.5)
                .text_color(color)
                .tooltip(huntaway_widgets::tooltip::text(title))
                .child(
                    Checkbox::new(SharedString::from(id), checked)
                        .on_change(move |v, w, cx| f(v, w, cx)),
                )
                .child(huntaway_a11y::text(text))
        };
        let (edit_this, host_s, cfg) = (this.clone(), host.to_string(), c.clone());
        let (del_this, del_host, del_cfg, del_used) =
            (this.clone(), host.to_string(), c.clone(), used_by.clone());
        div()
            .px(px(16.))
            .py(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().w(px(112.)).flex_none().truncate().text_px(12.5).child(huntaway_a11y::text(label.to_string())))
                    .children(agent_badge(c))
                    // In the mono font: GPUI measures what to cut off in the element's font, whatever the runs' are.
                    .child(div().min_w_0().flex_1().truncate().mono().text_px(11.5).child(line.build()))
                    .when(can_show_usage, |d| {
                        d.child(check(
                            format!("{name}-usage"),
                            c.show_usage,
                            "Show usage",
                            if config_proxy(c).is_some() {
                                "Check the proxy's Claude accounts' plan limits (with its management key) and show what's left in the sidebar, for the profiles that use it.".into()
                            } else {
                                "Check this login's plan limits and show what's left in the sidebar, for the profiles that use it. Off on new hosts, so copies of a login don't all ask.".into()
                            },
                            theme::muted(),
                            Box::new(set("show_usage")),
                        ))
                    })
                    .when(can_restart, |d| {
                        d.child(check(
                            format!("{name}-window"),
                            c.restart_window,
                            "Restart 5h window",
                            format!(
                                "{}When this login's 5-hour session window ends, start the next one right away with a one-word prompt (Haiku, or a low-effort Codex turn), so a new window is always running. Only plans with a 5-hour limit are sent anything.",
                                if no_window { "This login's plan has no 5-hour window, so nothing is sent. " } else { "" }
                            ),
                            if no_window { theme::faint() } else { theme::muted() },
                            Box::new(set("restart_window")),
                        ))
                    })
                    .when(can_copy && !acp, |d| {
                        d.child(
                            Button::new(SharedString::from(format!("{name}-copy")))
                                .small()
                                .ghost()
                                .title("Copy this login and settings to another host")
                                .icon(Icon::Copy, 12.)
                                .label("Copy login")
                                .on_click({
                                    let (this, host, cfg) = (this.clone(), host.to_string(), c.clone());
                                    move |_, window, cx| {
                                        let _ = this.update(cx, |p, cx| {
                                            p.open_copy_login(host.clone(), cfg.clone(), window, cx)
                                        });
                                    }
                                }),
                        )
                    })
                    .child(Button::new(SharedString::from(format!("{name}-edit"))).small().ghost().label("Edit").on_click(
                        move |_, window, cx| {
                            let _ = edit_this.update(cx, |p, cx| {
                                p.open_config_form(host_s.clone(), Some(cfg.clone()), None, window, cx)
                            });
                        },
                    ))
                    .child(
                        Button::new(SharedString::from(format!("{name}-delete")))
                            .small()
                            .ghost()
                            .title("Delete")
                            .icon(Icon::Trash2, 13.)
                            .on_click(move |_, _, cx| {
                                let used = if del_used.is_empty() {
                                    String::new()
                                } else {
                                    format!(
                                        " It's taken off {}; their threads that used it switch to the profile's default.",
                                        del_used.join(", ")
                                    )
                                };
                                let _ = del_this.update(cx, |p, cx| {
                                    p.ask(
                                        format!("Delete config {}", del_cfg.name),
                                        format!("Delete the config \"{}\"? The directory itself stays.{used}", del_cfg.name),
                                        "Delete config",
                                        true,
                                        del_host.clone(),
                                        "configs.delete",
                                        json!({"id": del_cfg.id}),
                                        cx,
                                    )
                                });
                            }),
                    ),
            )
            .children(err.map(|e| error_line(e).mt(px(4.))))
            .into_any_element()
    }

    /// Opens a config's form over the page: `config` to edit, else a new one on `host` (named `name`, to set up a
    /// config another host has).
    pub fn open_config_form(
        &mut self,
        host: String,
        config: Option<AgentConfig>,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let board = self.client.board().get();
        let page = cx.entity().downgrade();
        let client = self.client.clone();
        let form =
            cx.new(|cx| ConfigForm::new(&board, client, page, host, config, name, window, cx));
        self.dialog = Some(Dialog::Config(form));
        cx.notify();
    }
}

/// A config's form in its dialog (`ConfigModal`, `ConfigForm`).
pub struct ConfigForm {
    client: huntaway_client::Client,
    page: WeakEntity<SettingsPage>,
    host: String,
    host_name: String,
    initial: Option<AgentConfig>,
    preset: Option<String>,
    agent: Agent,
    name: Entity<TextInput>,
    dir: Entity<TextInput>,
    command: Entity<TextInput>,
    api_url: Entity<TextInput>,
    api_key: Entity<TextInput>,
    management_key: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
    /// Over a profile's form: told as it closes, with the id of the config it made.
    over: Option<OnDone>,
}

type OnDone = std::rc::Rc<dyn Fn(Option<String>, &mut App)>;

fn field_input(
    window: &mut Window,
    cx: &mut Context<ConfigForm>,
    text: &str,
    mono: bool,
    password: bool,
) -> Entity<TextInput> {
    let e = cx.new(|cx| {
        let mut style = InputStyle::field();
        if mono {
            style.font_family = theme::MONO.into();
        }
        TextInput::new(window, cx)
            .with_style(style)
            .with_text(text)
            .with_password(password)
    });
    cx.observe(&e, |_, _, cx| cx.notify()).detach();
    e
}

impl ConfigForm {
    /// Opened over a profile's form (`ConfigPicker`'s New config…), which `on_done` is told on.
    pub(super) fn over(mut self, on_done: impl Fn(Option<String>, &mut App) + 'static) -> Self {
        self.over = Some(std::rc::Rc::new(on_done));
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        board: &Board,
        client: huntaway_client::Client,
        page: WeakEntity<SettingsPage>,
        host: String,
        initial: Option<AgentConfig>,
        preset: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // A config set up on another host under this name keeps its agent here.
        let same_name = preset.as_ref().and_then(|n| {
            board
                .claude_configs
                .iter()
                .find(|c| &c.name == n)
                .map(|c| c.agent)
        });
        let agent = initial
            .as_ref()
            .map(|c| c.agent)
            .or(same_name)
            .unwrap_or(Agent::Claude);
        let dir = match &initial {
            Some(c) => c.config_dir.clone(),
            None => default_dir(agent, preset.as_deref()),
        };
        let name = initial
            .as_ref()
            .map(|c| c.name.clone())
            .or(preset.clone())
            .unwrap_or_default();
        let name_input = field_input(window, cx, &name, false, false);
        name_input.update(cx, |i, cx| {
            i.set_placeholder("work / personal", cx);
            i.set_disabled(preset.is_some(), window, cx);
        });
        let command = initial
            .as_ref()
            .and_then(|c| c.command.clone().flatten())
            .unwrap_or_default();
        let api_url = initial
            .as_ref()
            .and_then(|c| c.api_url.clone())
            .unwrap_or_default();
        let form = Self {
            host_name: host_name(board, &host),
            client,
            page,
            host,
            preset,
            agent,
            name: name_input,
            dir: field_input(window, cx, &dir, true, false),
            command: field_input(window, cx, &command, true, false),
            api_url: field_input(window, cx, &api_url, true, false),
            api_key: field_input(window, cx, "", true, true),
            management_key: field_input(window, cx, "", true, true),
            initial,
            busy: false,
            error: None,
            over: None,
        };
        form.api_url.update(cx, |i, cx| {
            i.set_placeholder("http://192.168.1.10:8317", cx)
        });
        form.command
            .update(cx, |i, cx| i.set_placeholder(ACP_DEFAULT_COMMAND, cx));
        if form.preset.is_none() {
            form.name.update(cx, |i, cx| i.focus(window, cx));
        }
        form
    }

    fn set_agent(&mut self, a: Agent, cx: &mut Context<Self>) {
        if self.initial.is_none()
            && self.dir.read(cx).text() == default_dir(self.agent, self.preset.as_deref())
        {
            let d = default_dir(a, self.preset.as_deref());
            self.dir.update(cx, |i, cx| i.set_text(&d, cx));
        }
        self.agent = a;
        cx.notify();
    }

    fn close(&self, cx: &mut App) {
        self.done(None, cx);
    }

    fn done(&self, made: Option<String>, cx: &mut App) {
        if let Some(over) = self.over.clone() {
            // After what it closes from: the form under it can be drawing this one.
            return cx.defer(move |cx| over(made, cx));
        }
        let _ = self.page.update(cx, |p, cx| {
            p.dialog = None;
            cx.notify();
        });
    }

    /// What the form sends (`configs.create`'s `config` or `configs.update`'s `patch`).
    fn payload(&self, cx: &App) -> Map<String, Value> {
        let text = |e: &Entity<TextInput>| e.read(cx).text().trim().to_string();
        let mut config = Map::new();
        config.insert("name".into(), text(&self.name).into());
        config.insert("config_dir".into(), text(&self.dir).into());
        config.insert("agent".into(), agent_info(self.agent).wire.into());
        if self.agent == Agent::Acp {
            let c = text(&self.command);
            config.insert(
                "command".into(),
                if c.is_empty() { Value::Null } else { c.into() },
            );
        }
        let initial = self.initial.as_ref();
        let had_url = initial
            .and_then(|c| c.api_url.as_ref())
            .is_some_and(|u| !u.is_empty());
        let proxied = self.agent == Agent::Claude && !text(&self.api_url).is_empty();
        let settings_proxy = self.settings_proxy(cx);
        let mgmt = text(&self.management_key);
        if settings_proxy.is_some() {
            if had_url {
                config.insert("api_url".into(), Value::Null);
                config.insert("api_key".into(), Value::Null);
            }
            if !mgmt.is_empty() {
                config.insert("management_key".into(), mgmt.into());
            }
        } else if !proxied {
            if had_url {
                config.insert("api_url".into(), Value::Null);
                config.insert("api_key".into(), Value::Null);
                config.insert("management_key".into(), Value::Null);
            }
        } else {
            config.insert("api_url".into(), text(&self.api_url).into());
            let key = text(&self.api_key);
            if !key.is_empty() {
                config.insert("api_key".into(), key.into());
            }
            if !mgmt.is_empty() {
                config.insert("management_key".into(), mgmt.into());
            }
        }
        config
    }

    /// A proxy its settings.json sets, as it was when the form opened.
    fn settings_proxy(&self, cx: &App) -> Option<String> {
        let initial = self.initial.as_ref()?;
        let proxied =
            self.agent == Agent::Claude && !self.api_url.read(cx).text().trim().is_empty();
        (self.agent == Agent::Claude
            && !proxied
            && initial.config_dir == self.dir.read(cx).text().trim())
        .then(|| initial.settings_api_url.clone().filter(|u| !u.is_empty()))
        .flatten()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.name.read(cx).text().trim().is_empty() {
            return;
        }
        let config = Value::Object(self.payload(cx));
        let (method, payload) = match &self.initial {
            Some(c) => ("configs.update", json!({"id": c.id, "patch": config})),
            None => ("configs.create", json!({"config": config})),
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let (client, host) = (self.client.clone(), self.host.clone());
        cx.spawn(async move |this, cx| {
            let r = client.mutate(&host, method, payload).await;
            let _ = this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(c) => f.done(c["id"].as_str().map(str::to_owned), cx),
                    Err(e) => f.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn default_dir(a: Agent, preset: Option<&str>) -> String {
    if a == Agent::Acp {
        return String::new();
    }
    let base = agent_info(a).dir;
    match preset {
        Some(n) => {
            let mut slug = String::new();
            let mut dash = false;
            for ch in n.to_lowercase().chars() {
                if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
                    slug.push(ch);
                    dash = false;
                } else if !dash {
                    slug.push('-');
                    dash = true;
                }
            }
            format!("{base}-{slug}")
        }
        None => base.to_string(),
    }
}

impl Render for ConfigForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let info = agent_info(self.agent);
        let proxied =
            self.agent == Agent::Claude && !self.api_url.read(cx).text().trim().is_empty();
        let settings_proxy = self.settings_proxy(cx);
        let title = match &self.initial {
            Some(_) => format!("Edit config on {}", self.host_name),
            None => format!("Add config on {}", self.host_name),
        };
        let this = cx.entity().downgrade();
        let close = this.clone();
        let submit = this.clone();
        let editing = self.initial.is_some();
        let named = !self.name.read(cx).text().trim().is_empty();
        let mut dir_help: Vec<AnyElement> = vec![if self.agent == Agent::Acp {
            help_code(&[
                (false, "On that host. Blank is the agent's own ("),
                (true, info.dir),
                (false, " for Antigravity). Set, it's passed as "),
                (true, info.env),
                (
                    false,
                    ", so the config has its own login, settings and history: run ",
                ),
                (true, &format!("{}=… agy", info.env)),
                (false, " there once to sign in."),
            ])
        } else {
            help_code(&[
                (false, "On that host. Passed as "),
                (true, info.env),
                (
                    false,
                    ", so each config has its own login, settings and history. Run ",
                ),
                (true, &format!("{}=… {}", info.env, info.wire)),
                (
                    false,
                    " there once to log in, or copy a login from another host.",
                ),
            ])
        }];
        if editing {
            dir_help.push(
                div()
                    .child(huntaway_a11y::text("Changing it moves agents to the new directory, but threads already started keep their conversation in the old one."))
                    .into_any_element(),
            );
        }
        let agent_buttons = div().flex().gap(px(6.)).children(AGENTS.iter().map(|a| {
            let on = a.id == self.agent;
            let this = this.clone();
            let id = a.id;
            div()
                .id(SharedString::from(format!("agent-{}", a.wire)))
                .map(huntaway_widgets::focus::button)
                .rounded(px(6.))
                .border_1()
                .px(px(10.))
                .py(px(4.))
                .text_px(12.5)
                .map(|d| {
                    if on {
                        d.border_color(theme::alpha(theme::accent(), 0.6))
                            .bg(theme::alpha(theme::accent(), 0.1))
                            .text_color(theme::fg())
                    } else {
                        d.border_color(theme::line())
                            .text_color(theme::muted())
                            .hover(|s| s.text_color(theme::fg()))
                    }
                })
                .child(huntaway_a11y::text(a.label))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |f, cx| f.set_agent(id, cx));
                })
        }));
        let has_key = self.initial.as_ref().is_some_and(|c| c.has_api_key);
        let has_mgmt = self.initial.as_ref().is_some_and(|c| c.has_management_key);
        self.api_key.update(cx, |i, cx| {
            i.set_placeholder(
                if has_key {
                    "Saved; type a new one to replace it"
                } else {
                    "sk-…"
                },
                cx,
            )
        });
        self.management_key.update(cx, |i, cx| {
            i.set_placeholder(
                if has_mgmt {
                    "Saved; type a new one to replace it"
                } else {
                    ""
                },
                cx,
            )
        });
        self.dir.update(cx, |i, cx| {
            i.set_placeholder(
                if self.agent == Agent::Acp {
                    info.dir
                } else {
                    ""
                },
                cx,
            )
        });
        Modal::new("config-form", title, move |_, cx| {
            let _ = close.update(cx, |f, cx| f.close(cx));
        })
        .on_submit(move |_, cx| {
            let _ = submit.update(cx, |f, cx| f.submit(cx));
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(Field::new("Name").child(self.name.clone()))
                .child({
                    let f = Field::new("Agent");
                    let f = if editing {
                        f.help(Help::new("help-agent", "Agent").child(div().child(
                            huntaway_a11y::text("Threads that have started keep the agent their conversation is with."),
                        )))
                    } else {
                        f
                    };
                    f.child(agent_buttons)
                })
                .when(self.agent == Agent::Acp, |d| {
                    d.child(
                        Field::new("Command")
                            .help(Help::new("help-command", "Command").child(help_code(&[
                                (
                                    false,
                                    "Any agent that speaks the Agent Client Protocol, as its program and arguments. Blank runs Google's Antigravity CLI (",
                                ),
                                (true, ACP_DEFAULT_COMMAND),
                                (false, "); sign in by running "),
                                (true, "agy"),
                                (false, " once."),
                            ])))
                            .child(self.command.clone()),
                    )
                })
                .child(
                    Field::new(if self.agent == Agent::Acp { "Config directory (optional)" } else { "Config directory" })
                        .help(Help::new("help-dir", "Config directory").children(dir_help))
                        .child(self.dir.clone()),
                )
                .when(self.agent == Agent::Claude, |d| {
                    d.child(
                        Field::new("Proxy (optional)")
                            .help(Help::new("help-proxy", "Proxy (optional)").child(help_code(&[
                                (
                                    false,
                                    "An Anthropic-compatible proxy, such as CLIProxyAPI pooling several subscriptions. Its agents, titles and terminals send their requests there (",
                                ),
                                (true, "ANTHROPIC_BASE_URL"),
                                (false, ") instead of using the directory's login; its settings, skills and history are still used."),
                            ])))
                            .child(self.api_url.clone()),
                    )
                })
                .when(proxied, |d| {
                    d.child(
                        Field::new("Proxy API key")
                            .help(Help::new("help-api-key", "Proxy API key").child(div().child(
                                huntaway_a11y::text("One of the proxy's client keys (ANTHROPIC_AUTH_TOKEN). It stays on the host."),
                            )))
                            .child(self.api_key.clone()),
                    )
                })
                .children(settings_proxy.clone().map(|p| {
                    div().text_px(12.).text_color(theme::faint()).child(
                        Rich::new()
                            .sans("Its settings.json sends its requests to ", theme::faint())
                            .mono(&p, theme::faint())
                            .sans(
                                ", so its usage is that proxy's Claude accounts' (with CLIProxyAPI's management key).",
                                theme::faint(),
                            )
                            .build(),
                    )
                }))
                .when(proxied || settings_proxy.is_some(), |d| {
                    d.child(
                        Field::new("Management key (optional)")
                            .help(Help::new("help-mgmt", "Management key (optional)").child(help_code(&[
                                (
                                    false,
                                    "CLIProxyAPI's management key, to show its Claude accounts' usage with Show usage (needs ",
                                ),
                                (true, "management.allow-remote: true"),
                                (false, " in its config). It can act as any of those accounts, so it stays on the host."),
                            ])))
                            .child(self.management_key.clone()),
                    )
                }),
        )
        .footer(
                    modal_footer().children(self.error.clone().map(error_box)).child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(Button::new("config-cancel").ghost().label("Cancel").on_click({
                                let this = this.clone();
                                move |_, _, cx| {
                                    let _ = this.update(cx, |f, cx| f.close(cx));
                                }
                            }))
                            .child(
                                Button::new("config-save")
                                    .primary()
                                    .disabled(!named || self.busy)
                                    .when(self.busy, |b| b.child(huntaway_widgets::loading::spinner(13., theme::fg())))
                                    .label(if editing { "Save" } else { "Add config" })
                                    .on_click(move |_, _, cx| {
                                        let _ = this.update(cx, |f, cx| f.submit(cx));
                                    }),
                            ),
                    ),
            12.,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_config_for_a_name_gets_a_folder_of_its_own() {
        assert_eq!(default_dir(Agent::Claude, None), "~/.claude");
        assert_eq!(
            default_dir(Agent::Codex, Some("Work stuff!")),
            "~/.codex-work-stuff-"
        );
        assert_eq!(default_dir(Agent::Acp, Some("x")), "");
    }
}

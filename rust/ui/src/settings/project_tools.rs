//! A project's Skills and MCP tab (AgentTools.tsx's `ProjectAgentTools`, agentTools/SkillsSection.tsx and
//! McpSection.tsx): the project's own skills and MCP servers (on or off, Edit, Delete; New skill and Add server open
//! tool_editors.rs' dialogs for the project), its switches for the host's global ones (the profile's default, or on or
//! off), and the skills and servers its agents got from elsewhere (Claude configs, plugins, the repository), which it can
//! turn off by name. `agentTools.project` is read while the tab shows, and again after each change.
//!
//! The switches of the ones from elsewhere save the whole list, so each click builds on the ones before it (not on what
//! was last read) and the saves go one at a time; while they save, they show as clicked (IA-63).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::query::QueryOptions;
use huntaway_editor::InputStyle;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Checkbox, Toggle};
use huntaway_widgets::help::Help;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{error_line, help_text};
use super::tool_editors::ToolDialog;
use super::tools::describe;

/// What the tab keeps while it shows: which "from elsewhere" lists are open.
#[derive(Default)]
pub struct ToolsTab {
    pub project: String,
    pub open: [bool; 2],
}

/// The switches of a project's skills and servers clicked while their saves are on their way: kept for the page's life,
/// as the saves go on with the tab (or Settings) left, each project's on its own.
#[derive(Default)]
struct Saves {
    /// The disabled lists as clicked (skills, servers), while saves are queued or running and until the list read
    /// after them has come.
    wanted: Option<(Vec<String>, Vec<String>)>,
    /// How many switches aren't saved yet: the lists go one at a time, in the order they were clicked.
    queue: VecDeque<Click>,
    saving: bool,
}

/// A switch clicked: which list it's in, its name, and what it was switched to.
struct Click {
    which: usize,
    name: String,
    on: bool,
}

impl Saves {
    fn set(&mut self, c: &Click, on: bool) {
        let Some((skills, servers)) = &mut self.wanted else {
            return;
        };
        let list = if c.which == 0 { skills } else { servers };
        list.retain(|n| *n != c.name);
        if !on {
            list.push(c.name.clone());
        }
    }
}

thread_local! {
    /// By the project's host and id.
    static SAVES: RefCell<HashMap<String, Saves>> = RefCell::default();
}

fn saves<R>(host: &str, project: &str, f: impl FnOnce(&mut Saves) -> R) -> R {
    SAVES.with(|s| {
        f(s.borrow_mut()
            .entry(format!("{host}\n{project}"))
            .or_default())
    })
}

const KEYS: [&str; 2] = ["disabled_skills", "disabled_mcp_servers"];

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

impl SettingsPage {
    pub(super) fn project_tools(
        &mut self,
        host: &str,
        project_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.local.tools_tab.project != project_id {
            self.local.tools_tab = ToolsTab {
                project: project_id.to_string(),
                ..Default::default()
            };
        }
        let read = self.query(
            host,
            "agentTools.project",
            json!({"project_id": project_id}),
            QueryOptions::default(),
            cx,
        );
        let err = self.action("project-tools").error.or_else(|| {
            read.value
                .clone()
                .and_then(|r| r.err())
                .map(|e| e.to_string())
        });
        let Some(mut tools) = read.value.clone().and_then(Result::ok) else {
            return err
                .map(error_line)
                .map(|e| e.into_any_element())
                .into_iter()
                .collect();
        };
        // The switches show as clicked while their saves are on their way and the list is read again after them, as
        // the React page's do: the read from before the last save came back would undo the clicks, and a click
        // building on it would send them undone.
        let wanted = saves(host, project_id, |s| {
            if !s.saving && s.queue.is_empty() && !read.waiting {
                s.wanted = None;
            }
            s.wanted.clone()
        });
        if let Some((skills, servers)) = wanted {
            tools["disabled_skills"] = json!(skills);
            tools["disabled_mcp_servers"] = json!(servers);
        }
        let seen: Vec<&Value> = tools["seen"]
            .as_object()
            .map(|o| o.values().collect())
            .unwrap_or_default();
        let last_seen = seen
            .iter()
            .filter_map(|s| s["at"].as_str())
            .max()
            .map(String::from);
        let global_names: Vec<String> = tools["global_skills"]
            .as_array()
            .into_iter()
            .chain(tools["global_mcp_servers"].as_array())
            .flatten()
            .filter_map(|g| g["name"].as_str().map(String::from))
            .collect();
        let mut seen_skills: Vec<(String, Option<String>)> = vec![];
        let mut seen_servers: Vec<(String, Option<String>)> = vec![];
        for s in &seen {
            for k in s["skills"].as_array().into_iter().flatten() {
                if let Some(n) = k["name"].as_str()
                    && !seen_skills.iter().any(|(x, _)| x == n)
                {
                    seen_skills.push((n.to_string(), None));
                }
            }
            for m in s["mcp_servers"].as_array().into_iter().flatten() {
                if let Some(n) = m["name"].as_str()
                    && !seen_servers.iter().any(|(x, _)| x == n)
                {
                    let detail: Vec<&str> = [m["source"].as_str(), m["status"].as_str()]
                        .into_iter()
                        .flatten()
                        .collect();
                    seen_servers.push((
                        n.to_string(),
                        (!detail.is_empty()).then(|| detail.join(" · ")),
                    ));
                }
            }
        }
        seen_skills.retain(|(n, _)| !global_names.contains(n));
        seen_servers.retain(|(n, _)| !global_names.contains(n));
        let own_skills: Vec<Value> = tools["skills"].as_array().cloned().unwrap_or_default();
        let own_servers: Vec<Value> = tools["mcp_servers"].as_array().cloned().unwrap_or_default();
        let skills = self.tools_section(
            host,
            project_id,
            &tools,
            0,
            &own_skills,
            &seen_skills,
            last_seen.as_deref(),
            window,
            cx,
        );
        let servers = self.tools_section(
            host,
            project_id,
            &tools,
            1,
            &own_servers,
            &seen_servers,
            last_seen.as_deref(),
            window,
            cx,
        );
        let mut out = vec![skills, servers];
        if let Some(e) = err {
            out.push(error_line(e).into_any_element());
        }
        out
    }

    /// A switch of a skill or server from elsewhere: the whole list saved, one save at a time.
    #[allow(clippy::too_many_arguments)]
    fn toggle_other(
        &mut self,
        host: &str,
        project: &str,
        which: usize,
        name: &str,
        on: bool,
        read: &Value,
        cx: &mut Context<Self>,
    ) {
        let click = Click {
            which,
            name: name.to_string(),
            on,
        };
        let idle = saves(host, project, |s| {
            s.wanted.get_or_insert_with(|| {
                (
                    strings(&read["disabled_skills"]),
                    strings(&read["disabled_mcp_servers"]),
                )
            });
            s.set(&click, on);
            s.queue.push_back(click);
            !std::mem::replace(&mut s.saving, true)
        });
        cx.notify();
        if !idle {
            return;
        }
        let (client, host, project) = (self.client.clone(), host.to_string(), project.to_string());
        cx.spawn(async move |this, cx| {
            let next = || {
                saves(&host, &project, |s| {
                    let Some(c) = s.queue.pop_front() else {
                        // All saved: the list is being read again (a change's answer comes after its group is asked
                        // for again), and shows as clicked until that read has come.
                        s.saving = false;
                        return None;
                    };
                    let (skills, servers) = s.wanted.clone().unwrap_or_default();
                    Some((if c.which == 0 { skills } else { servers }, c))
                })
            };
            while let Some((list, click)) = next() {
                let payload = json!({"project_id": project, "patch": {KEYS[click.which]: list}});
                let r = client
                    .mutate(&host, "agentTools.updateProject", payload)
                    .await;
                // One that couldn't be saved goes back, and isn't in those after it.
                if r.is_err() {
                    saves(&host, &project, |s| s.set(&click, !click.on));
                }
                let _ = this.update(cx, |p, cx| {
                    if p.local.tools_tab.project == project {
                        p.actions.entry("project-tools".into()).or_default().error =
                            r.err().map(|e| e.to_string());
                    }
                    cx.notify();
                });
            }
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn tools_section(
        &mut self,
        host: &str,
        project: &str,
        tools: &Value,
        which: usize,
        own: &[Value],
        seen: &[(String, Option<String>)],
        last_seen: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let (title, add, help, other, placeholder) = if which == 0 {
            (
                "Skills",
                "New skill",
                "This project's own skills, kept on its host rather than in the repository. Global ones (Settings → Skills and MCP) follow the profile's default unless you switch them here. Changes apply from each thread's next message.",
                "Skills",
                "pdf",
            )
        } else {
            (
                "MCP servers",
                "Add server",
                "This project's own MCP servers, on top of the board's. Their tools ask for approval like any other, unless you allow them. Global ones follow the profile's default unless you switch them here.",
                "Servers",
                "claude.ai Gmail",
            )
        };
        let run = {
            let (this, host) = (this.clone(), host.to_string());
            move |method: &'static str, payload: Value, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate("project-tools", &host, method, payload, |_, _, _| {}, cx)
                });
            }
        };
        let open_dialog = |item: Option<Value>| {
            let (this, host, project) = (this.clone(), host.to_string(), project.to_string());
            move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let which_dialog = if which == 0 {
                    ToolDialog::Skill(item.clone())
                } else {
                    ToolDialog::Server(item.clone())
                };
                let _ = this.update(cx, |p, cx| {
                    p.open_scoped_tool_dialog(
                        host.clone(),
                        Some(project.clone()),
                        which_dialog,
                        window,
                        cx,
                    )
                });
            }
        };
        // The project's own.
        let own_rows: Vec<AnyElement> = own
            .iter()
            .enumerate()
            .map(|(n, s)| {
                let id = s["id"].as_str().unwrap_or_default().to_string();
                let name = s["name"].as_str().unwrap_or_default().to_string();
                let enabled = s["enabled"].as_bool() != Some(false);
                let (run_t, id_t, project_t) = (run.clone(), id.clone(), project.to_string());
                let method = if which == 0 { "agentTools.updateSkill" } else { "agentTools.updateServer" };
                let field = if which == 0 { "skill" } else { "server" };
                let del = {
                    let (this, host, project, id, name) =
                        (this.clone(), host.to_string(), project.to_string(), id.clone(), name.clone());
                    move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                        let (what, method, action) = if which == 0 {
                            ("skill", "agentTools.removeSkill", "Delete skill")
                        } else {
                            ("MCP server", "agentTools.removeServer", "Delete server")
                        };
                        let _ = this.update(cx, |p, cx| {
                            p.ask(
                                format!("Delete {what} {name}"),
                                format!("Delete the {what} \"{name}\"?"),
                                action,
                                true,
                                host.clone(),
                                method,
                                json!({"project_id": project, "id": id}),
                                cx,
                            )
                        });
                    }
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .when(n > 0, |d| d.border_t_1().border_color(theme::alpha(theme::line(), 0.7)))
                    .child(
                        Toggle::new(SharedString::from(format!("own-{which}-{id}")), enabled, div())
                            .on_change(move |v, _, cx| {
                                run_t(method, json!({"project_id": project_t, "id": id_t, field: {"enabled": v}}), cx)
                            }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .mono()
                                    .text_px(12.5)
                                    .when(!enabled, |d| d.text_color(theme::faint()))
                                    .child(huntaway_a11y::text(name.clone())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_px(if which == 0 { 11.5 } else { 11. })
                                    .when(which == 1, |d| d.mono())
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(describe(s))),
                            ),
                    )
                    .when(which == 1, |d| {
                        let (run, id, project) = (run.clone(), id.clone(), project.to_string());
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .text_px(11.5)
                                .text_color(theme::muted())
                                .child(
                                    Checkbox::new(
                                        SharedString::from(format!("own-allow-{id}")),
                                        s["auto_allow"].as_bool() == Some(true),
                                    )
                                    .on_change(move |v, _, cx| {
                                        run("agentTools.updateServer", json!({"project_id": project, "id": id, "server": {"auto_allow": v}}), cx)
                                    }),
                                )
                                .child(huntaway_a11y::text("Allow all tools")),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("own-edit-{id}")))
                            .small()
                            .ghost()
                            .label("Edit")
                            .on_click(open_dialog(Some(s.clone()))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("own-delete-{id}")))
                            .small()
                            .ghost()
                            .title("Delete")
                            .icon(Icon::Trash2, 13.)
                            .on_click(del),
                    )
                    .into_any_element()
            })
            .collect();
        // The host's global ones, with the project's switch.
        let globals: Vec<Value> = tools[if which == 0 {
            "global_skills"
        } else {
            "global_mcp_servers"
        }]
        .as_array()
        .cloned()
        .unwrap_or_default();
        let replaced: Vec<String> = own
            .iter()
            .filter(|o| o["enabled"].as_bool() != Some(false))
            .filter_map(|o| o["name"].as_str().map(String::from))
            .collect();
        let shared = (!globals.is_empty()).then(|| {
            let rows: Vec<AnyElement> = globals
                .iter()
                .enumerate()
                .map(|(n, g)| {
                    let id = g["id"].as_str().unwrap_or_default().to_string();
                    let name = g["name"].as_str().unwrap_or_default().to_string();
                    let o = tools["project_switches"][&id].as_bool();
                    let profile_on = tools["profile_switches"][&id].as_bool() == Some(true);
                    let on = o.unwrap_or(profile_on);
                    let mine = replaced.contains(&name);
                    let source = g["source_id"]
                        .as_str()
                        .and_then(|sid| {
                            tools["skill_sources"]
                                .as_array()?
                                .iter()
                                .find(|s| s["id"].as_str() == Some(sid))?["name"]
                                .as_str()
                                .map(String::from)
                        })
                        .or_else(|| (g["builtin"].as_bool() == Some(true)).then(|| "built in".to_string()));
                    let (run, id_c, project) = (run.clone(), id.clone(), project.to_string());
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .py(px(8.))
                        .when(n > 0, |d| d.border_t_1().border_color(theme::alpha(theme::line(), 0.7)))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .mono()
                                        .text_px(12.5)
                                        .when(!on || mine, |d| d.text_color(theme::faint()))
                                        .child(huntaway_a11y::text(name.clone())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .truncate()
                                        .text_px(11.5)
                                        .text_color(theme::faint())
                                        .map(|d| {
                                            if mine {
                                                d.child(huntaway_a11y::text("Replaced by this project's own, while that's on"))
                                            } else {
                                                d.children(source.clone().map(|s| {
                                                    div()
                                                        .rounded(px(4.))
                                                        .bg(theme::raised())
                                                        .px(px(4.))
                                                        .text_px(10.5)
                                                        .text_color(theme::muted())
                                                        .child(huntaway_a11y::text(s))
                                                }))
                                                .child(huntaway_a11y::text(describe(g)))
                                            }
                                        }),
                                ),
                        )
                        .child(
                            Select::new(
                                SharedString::from(format!("global-{id}")),
                                match o {
                                    None => "",
                                    Some(true) => "on",
                                    Some(false) => "off",
                                },
                                vec![
                                    SelectOption::new("", format!("Profile default ({})", if profile_on { "on" } else { "off" })),
                                    SelectOption::new("on", "On"),
                                    SelectOption::new("off", "Off"),
                                ],
                            )
                            .map(super::parts::small_select_style)
                            .on_change(move |v, _, cx| {
                                let enabled = match v.as_ref() {
                                    "" => Value::Null,
                                    v => (v == "on").into(),
                                };
                                run(
                                    "agentTools.setSwitch",
                                    json!({"scope": "project", "scope_id": project, "item_id": id_c, "enabled": enabled}),
                                    cx,
                                )
                            }),
                        )
                        .into_any_element()
                })
                .collect();
            div()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::alpha(theme::line(), 0.7))
                .child(
                    div()
                        .px(px(12.))
                        .pt(px(8.))
                        .text_px(12.)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text(format!(
                            "Global {}",
                            if which == 0 { "skills" } else { "MCP servers" }
                        ))),
                )
                .children(rows)
                .into_any_element()
        });
        // The ones from elsewhere.
        let own_names: Vec<String> = own
            .iter()
            .filter_map(|o| o["name"].as_str().map(String::from))
            .collect();
        let disabled = strings(&tools[KEYS[which]]);
        let mut all: Vec<(String, Option<String>)> = seen
            .iter()
            .filter(|(n, _)| !own_names.contains(n))
            .cloned()
            .collect();
        for d in &disabled {
            if !all.iter().any(|(n, _)| n == d) {
                all.push((d.clone(), None));
            }
        }
        all.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then(a.0.cmp(&b.0))
        });
        let off = all.iter().filter(|(n, _)| disabled.contains(n)).count();
        let is_open = self.local.tools_tab.open[which];
        let counts = if all.is_empty() {
            "none seen yet".to_string()
        } else if off > 0 {
            format!("{} on, {off} off", all.len() - off)
        } else {
            format!("{} on", all.len())
        };
        let toggle_open = {
            let this = this.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    p.local.tools_tab.open[which] = !p.local.tools_tab.open[which];
                    cx.notify();
                });
            }
        };
        let adding = self.input(&format!("tools-off-{which}"), window, cx, |i| {
            let mut style = InputStyle::field();
            style.height = Some(px(28.));
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            i.with_style(style)
                .with_placeholder(format!("Turn off another by name, e.g. {placeholder}"))
        });
        let typed = adding.read(cx).text().trim().to_string();
        let read_now = tools.clone();
        let other_list = div()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::alpha(theme::line(), 0.7))
            .child(
                div()
                    .id(SharedString::from(format!("others-{which}")))
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(8.))
                    .text_px(12.5)
                    .text_color(theme::muted())
                    .hover(|s| s.text_color(theme::fg()))
                    .on_click(toggle_open)
                    .child(huntaway_widgets::icon(
                        if is_open { Icon::ChevronDown } else { Icon::ChevronRight },
                        13.,
                        theme::muted(),
                    ))
                    .child(huntaway_a11y::text(format!(
                        "{other} from Claude configs, plugins and the repository"
                    )))
                    .child(
                        div()
                            .ml_auto()
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(counts)),
                    )
                    .a11y(Node::new(Role::Button).expanded(is_open)),
            )
            .when(is_open, |d| {
                let rows: Vec<AnyElement> = all
                    .iter()
                    .map(|(name, detail)| {
                        let on = !disabled.contains(name);
                        let (this, host, project, name_c, read) = (
                            this.clone(),
                            host.to_string(),
                            project.to_string(),
                            name.clone(),
                            read_now.clone(),
                        );
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                Toggle::new(
                                    SharedString::from(format!("other-{which}-{name}")),
                                    on,
                                    SharedString::from(name.clone()),
                                )
                                .on_change(move |v, _, cx| {
                                    let _ = this.update(cx, |p, cx| {
                                        p.toggle_other(&host, &project, which, &name_c, v, &read, cx)
                                    });
                                }),
                            )
                            .children(detail.clone().map(|t| {
                                div()
                                    .truncate()
                                    .text_px(11.5)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(t))
                            }))
                            .into_any_element()
                    })
                    .collect();
                let (this_a, host_a, project_a, read_a, adding_a) = (
                    this.clone(),
                    host.to_string(),
                    project.to_string(),
                    read_now.clone(),
                    adding.clone(),
                );
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .border_t_1()
                        .border_color(theme::alpha(theme::line(), 0.7))
                        .px(px(12.))
                        .py(px(10.))
                        .when(!all.is_empty(), |d| {
                            d.child(div().flex().flex_col().gap(px(6.)).children(rows))
                        })
                        .child(div().text_px(11.5).text_color(theme::faint()).child(huntaway_a11y::text(
                            if all.is_empty() {
                                "Listed once this project's agents have run. Turning one off denies it to the agents from their next message.".to_string()
                            } else {
                                format!(
                                    "What this project's agent runs have reported{}. Turning one off denies it to the agents from their next message.",
                                    last_seen
                                        .map(|t| format!(" (last {})", super::parts::time_ago(t)))
                                        .unwrap_or_default()
                                )
                            },
                        )))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(div().flex_1().child(adding.clone()))
                                .child(
                                    Button::new(SharedString::from(format!("turn-off-{which}")))
                                        .small()
                                        .disabled(typed.is_empty())
                                        .label("Turn off")
                                        .on_click(move |_, _, cx| {
                                            let name = adding_a.read(cx).text().trim().to_string();
                                            if name.is_empty() {
                                                return;
                                            }
                                            adding_a.update(cx, |i, cx| i.set_text("", cx));
                                            let _ = this_a.update(cx, |p, cx| {
                                                p.toggle_other(&host_a, &project_a, which, &name, false, &read_a, cx)
                                            });
                                        }),
                                ),
                        ),
                )
            });
        // The section (`Section`): a card with its title, help and action.
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .relative()
            .child(huntaway_a11y::open(
                Node::new(Role::Generic)
                    .attr("class", "space-y-3 rounded-xl border border-line p-4"),
            ))
            .rounded(px(12.))
            .border_1()
            .border_color(theme::line())
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_px(13.)
                            .medium()
                            .child(huntaway_a11y::text(title)),
                    )
                    .child(
                        Help::new(SharedString::from(format!("help-tools-{which}")), title)
                            .children(help_text(&[help])),
                    )
                    .child(
                        div().ml_auto().child(
                            Button::new(SharedString::from(format!("add-own-{which}")))
                                .small()
                                .icon(Icon::Plus, 13.)
                                .label(add)
                                .on_click(open_dialog(None)),
                        ),
                    ),
            )
            .when(!own_rows.is_empty(), |d| {
                d.child(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme::alpha(theme::line(), 0.7))
                        .children(own_rows),
                )
            })
            .children(shared)
            .child(other_list)
            .into_any_element()
    }
}

//! Settings → Skills and MCP (agentTools/GlobalAgentToolsPanel.tsx): a host's global skills and MCP servers
//! (`agentTools.get`), each switched on or off by default per profile (`agentTools.setSwitch`), the skills from git
//! repositories by source (Update, Remove), the board's built-in skills, a server's Allow all tools, and Delete.
//!
//! New skill, Add MCP server, Add from git and Edit open tool_editors.rs' dialogs (R7.2). With several hosts that run
//! agents, a picker says whose tools these are (the one with profiles first, kept while it's offline).

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, prelude::*,
    px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_widgets::Icon;
use huntaway_widgets::controls::{Button, Checkbox};
use huntaway_widgets::help::Help;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::{Value, json};

use super::SettingsPage;
use super::parts::{
    can_run_agents, card, error_line, help_code, help_text, panel_heading, time_ago,
};
use super::tool_editors::ToolDialog;

/// What a skill or server says of itself in its row (`describe`, `serverSummary`).
pub fn describe(item: &Value) -> String {
    if item.get("content").is_some() {
        return item["description"].as_str().unwrap_or_default().to_string();
    }
    let c = &item["config"];
    match c["type"].as_str() {
        Some(t @ ("http" | "sse")) => format!("{t} · {}", c["url"].as_str().unwrap_or_default()),
        _ => {
            let mut parts = vec![c["command"].as_str().unwrap_or_default().to_string()];
            parts.extend(
                c["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a.as_str().map(String::from)),
            );
            parts.join(" ")
        }
    }
}

impl SettingsPage {
    pub(super) fn render_tools(
        &mut self,
        board: &Board,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hosts: Vec<_> = board.hosts.iter().filter(|h| can_run_agents(h)).collect();
        let with_profiles = |id: &str| board.profiles.iter().any(|p| &*p.host_id == id);
        let profiled: Vec<_> = hosts.iter().filter(|h| with_profiles(&h.id)).collect();
        let first = profiled
            .iter()
            .find(|h| h.local)
            .or(profiled.first())
            .map(|h| h.id.clone())
            .or_else(|| {
                hosts
                    .iter()
                    .find(|h| h.local)
                    .or(hosts.first())
                    .map(|h| h.id.clone())
            });
        // The host is settled once the board has loaded and kept while it's offline, so an open editor stays and a
        // change doesn't move to another host; only a host gone from the board is given up.
        let settled = self
            .local
            .tools_host
            .clone()
            .filter(|c| board.hosts.iter().any(|h| h.id == *c));
        if board.loaded && settled.is_none() {
            self.local.tools_host = first.clone();
        }
        let Some(host) = settled.or(first).or(board.local_host_id.clone()) else {
            return div().into_any_element();
        };
        let several = hosts.iter().any(|h| h.id != host);
        let picker = several.then(|| {
            let mut options: Vec<SelectOption> = hosts
                .iter()
                .map(|h| {
                    SelectOption::new(
                        h.id.clone(),
                        format!("{}{}", h.name, if h.local { " (this host)" } else { "" }),
                    )
                })
                .collect();
            if !hosts.iter().any(|h| h.id == host)
                && let Some(h) = board.hosts.iter().find(|h| h.id == host)
            {
                options.push(SelectOption::new(
                    h.id.clone(),
                    format!("{} (offline)", h.name),
                ));
            }
            let this = cx.entity().downgrade();
            div()
                .w(px(256.))
                .child(
                    Select::new("tools-host", host.clone(), options)
                        .map(super::parts::select_style)
                        .on_change(move |v, _, cx| {
                            let v = v.to_string();
                            let _ = this.update(cx, |p, cx| {
                                p.local.tools_host = Some(v);
                                cx.notify();
                            });
                        }),
                )
                .into_any_element()
        });
        let host_name = board
            .hosts
            .iter()
            .find(|h| h.id == host)
            .map_or("this host".into(), |h| h.name.clone());
        let offline = !hosts.iter().any(|h| h.id == host);
        let profiles: Vec<(String, String)> = board
            .profiles
            .iter()
            .filter(|p| *p.host_id == *host)
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let read = self.query(
            &host,
            "agentTools.get",
            Value::Null,
            QueryOptions::default(),
            cx,
        );
        let tools = read.value.clone().and_then(Result::ok);
        let action = self.action("tools");
        let err = action.error.clone().or_else(|| {
            read.value
                .clone()
                .and_then(|r| r.err())
                .map(|e| e.to_string())
        });
        let this = cx.entity().downgrade();
        let run = {
            let (this, host) = (this.clone(), host.clone());
            move |method: &'static str, payload: Value, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate("tools", &host, method, payload, |_, _, _| {}, cx)
                });
            }
        };
        let switches = tools
            .as_ref()
            .map(|t| t["profile_switches"].clone())
            .unwrap_or(Value::Null);
        let is_on = |profile: &str, id: &str| switches[profile][id].as_bool() == Some(true);
        let row = |item: &Value, n: usize| -> AnyElement {
            let id = item["id"].as_str().unwrap_or_default().to_string();
            let name = item["name"].as_str().unwrap_or_default().to_string();
            let server = item.get("auto_allow").is_some();
            let skill = item.get("content").is_some();
            let editable = !(skill
                && (!item["source_id"].is_null() || item["builtin"].as_bool() == Some(true)));
            let run = run.clone();
            let del = {
                let (this, host, id, name) = (this.clone(), host.clone(), id.clone(), name.clone());
                move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let (method, action) = if skill {
                        ("agentTools.removeSkill", "Delete skill")
                    } else {
                        ("agentTools.removeServer", "Delete server")
                    };
                    let _ = this.update(cx, |p, cx| {
                        p.ask(
                            format!("Delete {name}"),
                            format!(
                                "Delete \"{name}\" from every profile and project on this host?"
                            ),
                            action,
                            true,
                            host.clone(),
                            method,
                            json!({"project_id": null, "id": id}),
                            cx,
                        )
                    });
                }
            };
            div()
                .relative()
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).attr("class", "space-y-1.5 px-3 py-2.5"),
                ))
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(12.))
                .py(px(10.))
                .when(n > 0, |d| d.border_t_1().border_color(theme::alpha(theme::line(), 0.7)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(div().mono().text_px(12.5).child(huntaway_a11y::text(name.clone())))
                                .child(
                                    div()
                                        .truncate()
                                        .text_px(11.5)
                                        .text_color(theme::faint())
                                        .when(server, |d| d.mono())
                                        .child(huntaway_a11y::text(describe(item))),
                                ),
                        )
                        .when(server, |d| {
                            let (run, id) = (run.clone(), id.clone());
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
                                            SharedString::from(format!("allow-{id}")),
                                            item["auto_allow"].as_bool() == Some(true),
                                        )
                                        .on_change(move |v, _, cx| {
                                            run(
                                                "agentTools.updateServer",
                                                json!({"project_id": null, "id": id, "server": {"auto_allow": v}}),
                                                cx,
                                            )
                                        }),
                                    )
                                    .child(huntaway_a11y::text("Allow all tools")),
                            )
                        })
                        .when(editable, |d| {
                            let (this, host, item) = (this.clone(), host.clone(), item.clone());
                            d.child(Button::new(SharedString::from(format!("edit-{id}"))).small().ghost().label("Edit").on_click(
                                move |_, window, cx| {
                                    let which = if skill {
                                        ToolDialog::Skill(Some(item.clone()))
                                    } else {
                                        ToolDialog::Server(Some(item.clone()))
                                    };
                                    let _ = this.update(cx, |p, cx| p.open_tool_dialog(host.clone(), which, window, cx));
                                },
                            ))
                                .child(
                                    Button::new(SharedString::from(format!("delete-{id}")))
                                        .small()
                                        .ghost()
                                        .title("Delete")
                                        .icon(Icon::Trash2, 13.)
                                        .on_click(del),
                                )
                        }),
                )
                .when(!profiles.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.))
                            .text_px(11.5)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("On by default in"))
                            .children(profiles.iter().map(|(pid, pname)| {
                                let on = is_on(pid, &id);
                                let (run, pid, item_id) = (run.clone(), pid.clone(), id.clone());
                                div()
                                    .id(SharedString::from(format!("switch-{pid}-{item_id}")))
                                    .rounded_full()
                                    .border_1()
                                    .px(px(8.))
                                    .py(px(2.))
                                    .map(|d| {
                                        if on {
                                            d.border_color(theme::alpha(theme::accent(), 0.5))
                                                .bg(theme::alpha(theme::accent(), 0.15))
                                                .text_color(theme::fg())
                                        } else {
                                            d.border_color(theme::line())
                                                .text_color(theme::faint())
                                                .hover(|s| s.text_color(theme::muted()))
                                        }
                                    })
                                    .child(pname.clone())
                                    .on_click(move |_, _, cx| {
                                        run(
                                            "agentTools.setSwitch",
                                            json!({
                                                "scope": "profile",
                                                "scope_id": pid,
                                                "item_id": item_id,
                                                "enabled": if on { Value::Null } else { true.into() },
                                            }),
                                            cx,
                                        )
                                    })
                                    .a11y(
                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                            .text(pname.clone())
                                            .title(if on {
                                                format!("On by default in {pname}'s projects. Click to turn off.")
                                            } else {
                                                format!("Off by default in {pname}'s projects. Click to turn on.")
                                            }),
                                    )
                            })),
                    )
                })
                .into_any_element()
        };
        let section = |title: AnyElement, items: Vec<&Value>| {
            card()
                .child(
                    div()
                        .px(px(12.))
                        .pt(px(10.))
                        .text_px(12.)
                        .medium()
                        .text_color(theme::muted())
                        .child(title),
                )
                .children(items.into_iter().enumerate().map(|(n, i)| row(i, n)))
        };
        let mut body: Vec<AnyElement> = picker.into_iter().collect();
        let dashed = |text: String| {
            div()
                .rounded(px(12.))
                .border_1()
                .border_dashed()
                .border_color(theme::line())
                .p(px(12.))
                .text_px(12.5)
                .text_color(theme::muted())
                .child(huntaway_a11y::text(text))
                .into_any_element()
        };
        if offline {
            body.push(dashed(format!(
                "{host_name} is offline: its skills and MCP servers can't be read or changed until it's back."
            )));
        }
        if let Some(t) = &tools {
            if profiles.is_empty() {
                body.push(dashed(format!(
                    "{host_name} has no profiles, so its skills and MCP servers reach no agent and there is nothing to switch on.{}",
                    if several { " Pick the host your projects run on." } else { "" }
                )));
            }
            let skills: Vec<&Value> = t["skills"]
                .as_array()
                .map(|a| a.iter().collect())
                .unwrap_or_default();
            let servers: Vec<&Value> = t["mcp_servers"]
                .as_array()
                .map(|a| a.iter().collect())
                .unwrap_or_default();
            let sources: Vec<&Value> = t["skill_sources"]
                .as_array()
                .map(|a| a.iter().collect())
                .unwrap_or_default();
            if skills.len() + servers.len() == 0 && sources.is_empty() {
                body.push(
                    div()
                        .rounded(px(12.))
                        .border_1()
                        .border_dashed()
                        .border_color(theme::line())
                        .p(px(16.))
                        .text_px(12.5)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(
                            "No global skills or MCP servers on this host yet.",
                        ))
                        .into_any_element(),
                );
            }
            let own: Vec<&Value> = skills
                .iter()
                .copied()
                .filter(|s| s["source_id"].is_null() && s["builtin"].as_bool() != Some(true))
                .collect();
            if !own.is_empty() {
                body.push(section("Skills".into_any_element(), own).into_any_element());
            }
            for src in sources {
                let sid = src["id"].as_str().unwrap_or_default().to_string();
                let in_src: Vec<&Value> = skills
                    .iter()
                    .copied()
                    .filter(|s| s["source_id"].as_str() == Some(&sid))
                    .collect();
                let facts: Vec<String> = [
                    src["ref"].as_str().map(|r| format!("branch {r}")),
                    src["subdir"].as_str().map(|r| format!("folder {r}")),
                    src["commit"]
                        .as_str()
                        .map(|c| format!("commit {}", c.chars().take(7).collect::<String>())),
                    src["synced_at"]
                        .as_str()
                        .map(|s| format!("updated {}", time_ago(s))),
                ]
                .into_iter()
                .flatten()
                .collect();
                let name = src["name"].as_str().unwrap_or_default().to_string();
                let src_ids: Vec<String> = in_src
                    .iter()
                    .filter_map(|s| s["id"].as_str().map(String::from))
                    .collect();
                let src_id = sid.clone();
                let (run_u, sid_u) = (run.clone(), sid.clone());
                let (this_r, host_r, name_r, n_r) =
                    (this.clone(), host.clone(), name.clone(), in_src.len());
                body.push(
                    card()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .px(px(12.))
                                .py(px(10.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(12.))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.))
                                                .child(huntaway_widgets::icon(Icon::ChevronDown, 14., theme::faint()))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap(px(8.))
                                                                .text_px(12.5)
                                                                .medium()
                                                                .child(huntaway_widgets::icon(Icon::GitBranch, 12., theme::faint()))
                                                                .child(div().truncate().child(huntaway_a11y::text(name.clone())))
                                                                .child(div().text_px(11.5).text_color(theme::faint()).child(huntaway_a11y::text(format!(
                                                                    "{} skill{}",
                                                                    in_src.len(),
                                                                    if in_src.len() == 1 { "" } else { "s" }
                                                                )))),
                                                        )
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .mono()
                                                                .text_px(11.5)
                                                                .text_color(theme::faint())
                                                                .child(src["url"].as_str().unwrap_or_default().to_string()),
                                                        )
                                                        .child(super::parts::facts(facts.join(" · "))),
                                                ),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!("update-{sid}")))
                                                .small()
                                                .ghost()
                                                .title("Clone the repository again and bring its skills up to date")
                                                .icon(Icon::RefreshCw, 13.)
                                                .label("Update")
                                                .on_click(move |_, _, cx| run_u("agentTools.updateSource", json!({"id": sid_u}), cx)),
                                        )
                                        .child(
                                            Button::new(SharedString::from(format!("remove-src-{sid}")))
                                                .small()
                                                .ghost()
                                                .title("Remove the source and its skills")
                                                .icon(Icon::Trash2, 13.)
                                                .on_click(move |_, _, cx| {
                                                    let sid = sid.clone();
                                                    let _ = this_r.update(cx, |p, cx| {
                                                        p.ask(
                                                            format!("Remove {name_r}"),
                                                            format!(
                                                                "Remove \"{name_r}\" and its {n_r} skill{} from every profile and project on this host?",
                                                                if n_r == 1 { "" } else { "s" }
                                                            ),
                                                            "Remove source",
                                                            true,
                                                            host_r.clone(),
                                                            "agentTools.removeSource",
                                                            json!({"id": sid}),
                                                            cx,
                                                        )
                                                    });
                                                }),
                                        ),
                                )
                                .children(src["error"].as_str().map(|e| {
                                    div().text_px(11.5).text_color(theme::tw::red_400()).child(huntaway_a11y::text(format!(
                                        "The last update failed, so these skills are as they were: {e}"
                                    )))
                                }))
                                .when(!profiles.is_empty() && !src_ids.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .items_center()
                                            .gap(px(6.))
                                            .text_px(11.5)
                                            .text_color(theme::faint())
                                            .child(huntaway_a11y::text("All skills on by default in"))
                                            .children(profiles.iter().map(|(pid, pname)| {
                                                let count = src_ids.iter().filter(|id| is_on(pid, id)).count();
                                                let all = count == src_ids.len();
                                                let (run, pid, sid) = (run.clone(), pid.clone(), src_id.clone());
                                                div()
                                                    .id(SharedString::from(format!("switch-all-{pid}-{sid}")))
                                                    .rounded_full()
                                                    .border_1()
                                                    .px(px(8.))
                                                    .py(px(2.))
                                                    .map(|d| {
                                                        if all {
                                                            d.border_color(theme::alpha(theme::accent(), 0.5))
                                                                .bg(theme::alpha(theme::accent(), 0.15))
                                                                .text_color(theme::fg())
                                                        } else if count > 0 {
                                                            d.border_color(theme::alpha(theme::accent(), 0.3))
                                                                .text_color(theme::muted())
                                                        } else {
                                                            d.border_color(theme::line())
                                                                .text_color(theme::faint())
                                                                .hover(|s| s.text_color(theme::muted()))
                                                        }
                                                    })
                                                    .child(pname.clone())
                                                    .on_click(move |_, _, cx| {
                                                        run(
                                                            "agentTools.setSwitch",
                                                            json!({
                                                                "scope": "profile",
                                                                "scope_id": pid,
                                                                "source_id": sid,
                                                                "enabled": if all { Value::Null } else { true.into() },
                                                            }),
                                                            cx,
                                                        )
                                                    })
                                                    .a11y(
                                                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                                            .text(pname.clone())
                                                            .title(if all {
                                                                format!("All on by default in {pname}'s projects. Click to turn them all off.")
                                                            } else {
                                                                format!(
                                                                    "{count} of {} on in {pname}. Click to turn them all on.",
                                                                    src_ids.len()
                                                                )
                                                            }),
                                                    )
                                            })),
                                    )
                                }),
                        )
                        .children(in_src.into_iter().enumerate().map(|(n, i)| row(i, n + 1)))
                        .into_any_element(),
                );
            }
            let builtin: Vec<&Value> = skills
                .iter()
                .copied()
                .filter(|s| s["builtin"].as_bool() == Some(true))
                .collect();
            if !builtin.is_empty() {
                body.push(
                    section(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(huntaway_a11y::text("Built into the board"))
                            .child(Help::new("help-builtin", "About the built-in skills").children(help_text(&[
                                "These come with the board and can't be edited. Every learning thread has them, whatever is switched on here.",
                                "Other tasks have them only where they're switched on. A skill of yours with the same name takes the place of one.",
                            ])))
                            .into_any_element(),
                        builtin,
                    )
                    .into_any_element(),
                );
            }
            if !servers.is_empty() {
                body.push(section("MCP servers".into_any_element(), servers).into_any_element());
            }
        }
        div()
            .child(huntaway_a11y::open(huntaway_a11y::Node::new(huntaway_a11y::Role::Region)))
            .child(panel_heading(
                "Skills and MCP",
                Some(
                    "Skills and MCP servers for agents, kept on the host rather than in a repository. Saved as you change them."
                        .into(),
                ),
                Some(vec![
                    div()
                        .child(
                            huntaway_a11y::text("Each profile switches them on or off by default for its projects, and a project can override that in its settings, or add its own."),
                        )
                        .into_any_element(),
                    help_code(&[
                        (false, "Skills can also come from a git repository, as with "),
                        (true, "npx skills"),
                        (false, ": add the repository, then switch on the skills you want."),
                    ]),
                ]),
                false,
                {
                    let open = |which: fn() -> ToolDialog| {
                        let (this, host) = (this.clone(), host.clone());
                        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                            let _ = this.update(cx, |p, cx| p.open_tool_dialog(host.clone(), which(), window, cx));
                        }
                    };
                    vec![
                        Button::new("add-source")
                            .small()
                            .icon(Icon::GitBranch, 13.)
                            .label("Add from git")
                            .on_click(open(|| ToolDialog::Source))
                            .into_any_element(),
                        Button::new("new-skill")
                            .small()
                            .icon(Icon::Plus, 13.)
                            .label("New skill")
                            .on_click(open(|| ToolDialog::Skill(None)))
                            .into_any_element(),
                        Button::new("add-server")
                            .small()
                            .icon(Icon::Plus, 13.)
                            .label("Add MCP server")
                            .on_click(open(|| ToolDialog::Server(None)))
                            .into_any_element(),
                    ]
                },
            ))
            .child(div().mt(px(20.)).flex().flex_col().gap(px(12.)).children(body))
            .children(err.map(|e| error_line(e).mt(px(8.))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_described_by_how_it_runs() {
        assert_eq!(
            describe(&json!({"content": "x", "description": "Does a thing"})),
            "Does a thing"
        );
        assert_eq!(
            describe(&json!({"config": {"type": "http", "url": "https://x/mcp"}})),
            "http · https://x/mcp"
        );
        assert_eq!(
            describe(&json!({"config": {"command": "npx", "args": ["-y", "srv"]}})),
            "npx -y srv"
        );
    }
}

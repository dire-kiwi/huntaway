//! What a workflow's templates and agent steps pick from: the `{{…}}` values a template's field completes
//! (TemplateField.tsx with templateCompletion.ts) and an agent step's skills and MCP servers
//! (settings/AgentStepTools.tsx, from the project's `agentTools.project`).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_editor::{
    CompletionItem, Completions, InputEvent, InputStyle, TextInput,
    completion::{template_pick, template_typed},
};
use huntaway_protocol::contracts::{
    ProjectAgentTools, WorkflowGraph, WorkflowNode, WorkflowOutput,
};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::editor::WorkflowEditor;

/// The values every template has, as the server's `render` fills them in (`VALUES`).
const VALUES: [(&str, &str); 7] = [
    ("task.key", "The task's key"),
    ("task.title", "The task's title"),
    ("task.description", "The task's description"),
    ("branch", "The task's branch"),
    ("commit", "The commit the run is on"),
    ("workflow", "The workflow's name"),
    ("issues", "The issues the run's verdict steps found"),
];

/// The values a template of step `me` in `g` can use: those of every template, then each other step's output
/// (`templateValues`).
pub fn template_values(g: &WorkflowGraph, me: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = VALUES
        .iter()
        .map(|(n, l)| (n.to_string(), l.to_string()))
        .collect();
    for n in &g.nodes {
        let id = n.id();
        if id == me {
            continue;
        }
        match n {
            WorkflowNode::Agent(a) => {
                let name = if a.name.is_empty() { id } else { &a.name };
                let verdict = a.output == WorkflowOutput::Verdict;
                out.push((
                    format!("{id}.text"),
                    if verdict {
                        format!("{name}'s summary")
                    } else {
                        format!("{name}'s last message")
                    },
                ));
                if verdict {
                    out.push((format!("{id}.issues"), format!("The issues {name} found")));
                    out.push((
                        format!("{id}.verdict"),
                        format!("{name}'s verdict: pass or issues"),
                    ));
                }
            }
            WorkflowNode::OpenPr(_) => {
                out.push((format!("{id}.text"), "The pull request's address".into()))
            }
            WorkflowNode::Split(_) => out.push((
                format!("{id}.path"),
                "The path the A/B test took: A, B…".into(),
            )),
            _ => {}
        }
    }
    out
}

/// The values that match what's typed: those starting with it first, then those containing it (`templateMatches`).
pub fn template_matches(values: &[(String, String)], query: &str) -> Vec<(String, String)> {
    let q = query.to_lowercase();
    let starts: Vec<_> = values
        .iter()
        .filter(|(n, _)| n.to_lowercase().starts_with(&q))
        .cloned()
        .collect();
    let rest = values
        .iter()
        .filter(|v| !starts.contains(v) && v.0.to_lowercase().contains(&q))
        .cloned();
    starts.iter().cloned().chain(rest).collect()
}

/// The completion source of a template's field: `values` is read as it's asked, so it follows the graph.
pub fn template_source(
    values: Rc<RefCell<Vec<(String, String)>>>,
) -> huntaway_editor::CompletionSource {
    Box::new(move |text, caret| {
        let (start, query) = template_typed(text, caret)?;
        let matches = template_matches(&values.borrow(), &query);
        if matches.is_empty() {
            return None;
        }
        Some(Completions {
            range: template_pick(text, caret, start),
            items: matches
                .into_iter()
                .map(|(name, label)| {
                    let put = format!("{{{{{name}}}}}");
                    CompletionItem::new(put.clone(), label, put)
                })
                .collect(),
            title: None,
            width: px(296.),
            caret: None,
            below_line: false,
            name: None,
            enter_breaks: false,
        })
    })
}

/// The skills and MCP servers a project's agents have, to pick from (`stepToolChoices`).
pub fn step_tool_choices(
    t: &ProjectAgentTools,
    config: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let on = |id: &str| {
        t.project_switches
            .get(id)
            .or_else(|| t.profile_switches.get(id))
            .copied()
            .unwrap_or(false)
    };
    let seen = t.seen.get(config.unwrap_or("")).or_else(|| t.seen.get(""));
    let mut skills: Vec<String> = t
        .skills
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.name.clone())
        .chain(
            t.global_skills
                .iter()
                .filter(|s| s.enabled && on(&s.id))
                .map(|s| s.name.clone()),
        )
        .chain(
            seen.into_iter()
                .flat_map(|s| s.skills.iter().map(|k| k.name.clone())),
        )
        .filter(|n| !t.disabled_skills.contains(n))
        .collect();
    let mut servers: Vec<String> = t
        .mcp_servers
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.name.clone())
        .chain(
            t.global_mcp_servers
                .iter()
                .filter(|s| s.enabled && on(&s.id))
                .map(|s| s.name.clone()),
        )
        .chain(
            seen.into_iter()
                .flat_map(|s| s.mcp_servers.iter().filter_map(|m| m.name.clone())),
        )
        .filter(|n| !t.disabled_mcp_servers.contains(n))
        .collect();
    let tidy = |l: &mut Vec<String>| {
        l.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
        l.dedup();
    };
    tidy(&mut skills);
    tidy(&mut servers);
    (skills, servers)
}

/// A name to pick (`Chip`): `strike` crosses it out when it isn't picked (a server turned off).
fn chip(
    id: SharedString,
    label: String,
    on: bool,
    strike: bool,
    click: impl Fn(&mut WorkflowEditor, &mut Context<WorkflowEditor>) + 'static,
    cx: &mut Context<WorkflowEditor>,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .px(px(8.))
        .rounded_full()
        .border_1()
        .mono()
        .text_px(11.5)
        .cursor_pointer()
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
        .when(!on && strike, |d| d.line_through())
        .when(on, |d| d.child(icon(Icon::Check, 11., theme::fg())))
        .child(label.clone())
        .on_click(cx.listener(move |e, _, _, cx| {
            click(e, cx);
            cx.notify();
        }))
        .a11y(Node::new(Role::Button).text(label).pressed(on))
        .into_any_element()
}

impl WorkflowEditor {
    /// An agent step's skills and MCP servers (`AgentStepTools`).
    pub(super) fn step_tools(
        &mut self,
        id: &str,
        config: Option<&str>,
        skills: &[String],
        disabled: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let read = self.tools.state.get().value;
        let tools = match &read {
            Some(Ok(v)) => serde_json::from_value::<ProjectAgentTools>(v.clone()).ok(),
            _ => None,
        };
        let failed = tools.is_none() && matches!(read, Some(Err(_)));
        let (choices_skills, choices_servers) = tools
            .as_ref()
            .map(|t| step_tool_choices(t, config))
            .unwrap_or_default();
        let skill_names: Vec<String> = choices_skills
            .iter()
            .cloned()
            .chain(
                skills
                    .iter()
                    .filter(|s| !choices_skills.contains(s))
                    .cloned(),
            )
            .collect();
        let server_names: Vec<String> = choices_servers
            .iter()
            .cloned()
            .chain(
                disabled
                    .iter()
                    .filter(|s| !choices_servers.contains(s))
                    .cloned(),
            )
            .collect();

        let mut row = div().flex().flex_wrap().gap(px(4.));
        for s in &skill_names {
            let (owner, name) = (id.to_string(), s.clone());
            row = row.child(chip(
                SharedString::from(format!("{id}:skill:{s}")),
                format!("/{s}"),
                skills.contains(s),
                false,
                move |e, _| e.toggle_skill(&owner, &name),
                cx,
            ));
        }
        let adding = self.skill_input(id, window, cx);
        let typed = !adding.read(cx).text().trim().is_empty();
        row = row.child(
            div()
                .flex()
                .items_center()
                .child(div().w(px(112.)).child(adding))
                .when(typed, |d| {
                    d.child(
                        div()
                            .ml(px(-20.))
                            .child(icon(Icon::Plus, 12., theme::faint())),
                    )
                }),
        );
        let label = |t: &'static str| {
            div()
                .text_tw_xs()
                .medium()
                .text_color(theme::muted())
                .child(huntaway_a11y::text(t))
        };
        let note = |t: String| {
            div()
                .text_px(11.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text(t))
        };
        let skills_box = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label("Skills"))
            .child(row)
            .child(note(format!(
                "{}It's asked to use the ones picked, as a message naming them asks a thread's agent.",
                if tools.is_some() && choices_skills.is_empty() {
                    "The project's agents have no skills from the board yet. "
                } else {
                    ""
                }
            )))
            .a11y(Node::new(Role::Generic).attr("data-testid", "step-skills"));

        let mut servers_box = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label("MCP servers"));
        if server_names.is_empty() {
            servers_box = servers_box.child(note(
                if failed {
                    "Couldn't read the project's MCP servers."
                } else if tools.is_some() {
                    "The project's agents have none."
                } else {
                    "…"
                }
                .into(),
            ));
        } else {
            let mut row = div().flex().flex_wrap().gap(px(4.));
            for s in &server_names {
                let (owner, name) = (id.to_string(), s.clone());
                row = row.child(chip(
                    SharedString::from(format!("{id}:server:{s}")),
                    s.clone(),
                    !disabled.contains(s),
                    true,
                    move |e, _| e.toggle_server(&owner, &name),
                    cx,
                ));
            }
            servers_box = servers_box.child(row).child(note(
                "It has the project's servers, as its threads do: click one to turn it off for this step.".into(),
            ));
        }
        vec![
            skills_box.into_any_element(),
            servers_box
                .a11y(Node::new(Role::Generic).attr("data-testid", "step-mcp-servers"))
                .into_any_element(),
        ]
    }

    fn agent_list(&self, id: &str, key: &str) -> Vec<String> {
        let Some(WorkflowNode::Agent(a)) = super::graph::node(&self.graph, id) else {
            return vec![];
        };
        match key {
            "skills" => a.skills.clone().unwrap_or_default(),
            _ => a.disabled_mcp_servers.clone().unwrap_or_default(),
        }
    }

    fn toggle_skill(&mut self, id: &str, name: &str) {
        let mut skills = self.agent_list(id, "skills");
        if let Some(i) = skills.iter().position(|s| s == name) {
            skills.remove(i);
        } else {
            skills.push(name.to_string());
        }
        self.update(id, &[("skills", Some(json!(skills)))]);
    }

    fn toggle_server(&mut self, id: &str, name: &str) {
        let mut off = self.agent_list(id, "disabled");
        if let Some(i) = off.iter().position(|s| s == name) {
            off.remove(i);
        } else {
            off.push(name.to_string());
        }
        let v = (!off.is_empty()).then(|| json!(off));
        self.update(id, &[("disabled_mcp_servers", v)]);
    }

    /// The skill typed in "Another skill", added (its `/` or `$` taken off) and the field cleared.
    fn add_skill(&mut self, id: &str, input: &Entity<TextInput>, cx: &mut Context<Self>) {
        let raw = input.read(cx).text();
        let name = raw.trim().trim_start_matches(['/', '$']).to_string();
        let skills = self.agent_list(id, "skills");
        if !name.is_empty() && !skills.contains(&name) {
            let mut next = skills;
            next.push(name);
            self.update(id, &[("skills", Some(json!(next)))]);
        }
        if !raw.is_empty() {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
        cx.notify();
    }

    /// "Another skill": Enter or leaving it adds what's typed.
    fn skill_input(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let key = format!("{id}:skill-add");
        let fresh = !self.inputs.contains_key(&key);
        let style = InputStyle {
            height: Some(px(24.)),
            font_size: px(11.5),
            ..InputStyle::field()
        };
        let input = self.typed_input(
            &key,
            "",
            "Another skill",
            style,
            false,
            |_, _| {},
            window,
            cx,
        );
        if fresh {
            let owner = id.to_string();
            cx.subscribe(&input, move |e: &mut Self, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Submit(_) | InputEvent::Blurred) {
                    e.add_skill(&owner, &input, cx);
                }
            })
            .detach();
        }
        input
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph() -> WorkflowGraph {
        serde_json::from_value(json!({"nodes": [
            {"id": "start", "kind": "trigger", "on": "manual", "x": 0, "y": 0},
            {"id": "reviewer", "kind": "agent", "name": "Reviewer", "prompt": "", "output": "verdict", "x": 0, "y": 0},
            {"id": "notes", "kind": "agent", "name": "", "prompt": "", "output": "text", "x": 0, "y": 0},
            {"id": "pr", "kind": "open_pr", "title": "", "body": "", "x": 0, "y": 0},
            {"id": "ab", "kind": "split", "weights": [50, 50], "x": 0, "y": 0}
        ], "edges": []}))
        .expect("a graph")
    }

    #[test]
    fn a_template_offers_every_template_s_values_then_the_other_steps_outputs() {
        let names: Vec<String> = template_values(&graph(), "notes")
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names[..7], VALUES.map(|(n, _)| n.to_string()));
        assert_eq!(
            names[7..],
            [
                "reviewer.text",
                "reviewer.issues",
                "reviewer.verdict",
                "pr.text",
                "ab.path"
            ]
        );
        let all = template_values(&graph(), "pr");
        assert!(
            all.iter()
                .any(|(n, l)| n == "notes.text" && l == "notes's last message")
        );
    }

    #[test]
    fn matches_that_start_with_what_s_typed_come_first() {
        let names: Vec<String> = template_matches(&template_values(&graph(), "x"), "iss")
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(names, ["issues", "reviewer.issues"]);
    }
}

//! A project's workflows in GPUI (HE-141, G5.3 of docs/plan/rust/04-milestones.md): the Workflows section of its
//! settings (settings/Workflows.tsx), the canvas editor (settings/workflows/), a task's workflow tabs and its details'
//! list of workflows (task/Workflows.tsx), and a workflow approval's steps (task/thread/workflowChange.tsx).
//!
//! The section is drawn by the settings page ([`SettingsPage::project_workflows`], from project.rs): the list is
//! `workflows.list` read through [`SettingsPage::query`] (read again on the board's `workflows_changed`), each row's
//! switch and delete are `workflows.update` and `.delete`, and the project's switch is `projects.update`'s
//! `use_workflows`. What the section keeps while it shows (the editor open) is a [`Local`] in the element's keyed state.
//! The editor ([`editor::WorkflowEditor`]) is an entity of its own, drawn as a dialog over the page.
//!
//! - [`text`]: how a node reads (`text.tsx`); [`graph`]: the rules of changing a graph (`graph.ts`, `useGraph.ts`);
//!   [`geometry`]: where things are on the canvas; [`layout`]: Arrange; [`presets`]: the new workflows' graphs.
//! - [`run`]: a task's workflow tabs and its details' list; [`steps`]: a workflow's steps as its approval lists them.

mod canvas;
pub mod editor;
pub mod geometry;
pub mod graph;
mod inspector;
pub mod layout;
pub mod presets;
pub mod run;
pub mod steps;
pub mod text;
mod tools;

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, Context, Entity, Hsla, IntoElement, ParentElement, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_client::board::HostItem;
use huntaway_client::query::QueryOptions;
use huntaway_protocol::contracts::{Workflow, WorkflowGraph};
use huntaway_protocol::domain::Project;
use huntaway_widgets::controls::{Button, Toggle, toggle_field};
use huntaway_widgets::help::Help;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use crate::settings::SettingsPage;
use crate::settings::parts::error_line;
use editor::{Opened, WorkflowEditor};
use huntaway_a11y::{A11yExt as _, Node, Role};
use presets::{PRESETS, PresetSource};

/// What the section keeps while it shows.
#[derive(Default)]
pub struct Local {
    editor: Option<Entity<WorkflowEditor>>,
}

/// Opens the editor on a workflow (or a new one).
type OpenEditor = Rc<dyn Fn(Opened, &mut Window, &mut App)>;

/// The name of the change a row's switch and the project's switch make: its failure shows under the list.
const CHANGE: &str = "workflows-change";

impl SettingsPage {
    /// The project's Workflows section (`ProjectWorkflows`).
    pub(crate) fn project_workflows(
        &mut self,
        project: &HostItem<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let host = project.host_id.to_string();
        let state = window.use_keyed_state(
            SharedString::from(format!("workflows-{}", project.id)),
            cx,
            |_, _| Local::default(),
        );
        let read = self.query(
            &host,
            "workflows.list",
            json!({"project_id": project.id}),
            QueryOptions::default(),
            cx,
        );
        let (list, failed) = match read.value {
            Some(Ok(v)) => (serde_json::from_value::<Vec<Workflow>>(v).ok(), None),
            Some(Err(e)) => (None, Some(e.to_string())),
            None => (None, None),
        };
        let board = self.client.board().get();
        let this = cx.entity().downgrade();
        // Who reviews and summarises its tasks: its own, or else its profile's.
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *project.host_id && p.id == project.profile_id);
        let source = PresetSource {
            auto_review: project.auto_review,
            auto_summary: project.auto_summary,
            review_rounds: project.review_rounds,
            reviewers: if project.reviewers.is_empty() {
                profile.map(|p| p.reviewers.clone()).unwrap_or_default()
            } else {
                project.reviewers.clone()
            },
            summarizers: if project.summarizers.is_empty() {
                profile.map(|p| p.summarizers.clone()).unwrap_or_default()
            } else {
                project.summarizers.clone()
            },
        };
        let open = {
            let (state, client, project, this) = (
                state.clone(),
                self.client.clone(),
                project.clone(),
                this.clone(),
            );
            Rc::new(move |opened: Opened, window: &mut Window, cx: &mut App| {
                let weak = state.downgrade();
                let page = this.clone();
                let (host, id) = (project.host_id.to_string(), project.id.clone());
                let project = project.clone();
                let editor = cx.new(|cx| {
                    WorkflowEditor::new(
                        client.clone(),
                        project,
                        opened,
                        Rc::new(move |switch, cx: &mut App| {
                            let _ = page.update(cx, |p, cx| {
                                if let Some(a) = p.actions.get_mut(CHANGE) {
                                    a.error = None;
                                }
                                // The first workflow of the board's own steps takes its place (`switchToWorkflows`),
                                // and the tab says why if it couldn't.
                                if switch {
                                    let patch = json!({"id": id, "patch": {"use_workflows": true}});
                                    p.mutate(
                                        CHANGE,
                                        &host,
                                        "projects.update",
                                        patch,
                                        |_, _, _| {},
                                        cx,
                                    );
                                }
                                cx.notify();
                            });
                        }),
                        Rc::new(move |cx: &mut App| {
                            let _ = weak.update(cx, |s, cx| {
                                s.editor = None;
                                cx.notify();
                            });
                        }),
                        window,
                        cx,
                    )
                });
                state.update(cx, |s, cx| {
                    s.editor = Some(editor);
                    cx.notify();
                });
            })
        };

        // Whether the project's workflows take its tasks across the board.
        let use_workflows = {
            let (this, host, id) = (this.clone(), host.clone(), project.id.clone());
            Toggle::new(
                "use-workflows",
                project.use_workflows,
                huntaway_a11y::text("Use workflows instead of the board's default"),
            )
            .on_change(move |on, _, cx| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        CHANGE,
                        &host,
                        "projects.update",
                        json!({"id": id, "patch": {"use_workflows": on}}),
                        |_, _, _| {},
                        cx,
                    )
                });
            })
        };
        let bold = |t: &'static str| {
            div()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::fg())
                .child(huntaway_a11y::text(t))
        };
        let help = Help::new("help-use-workflows", "Use workflows instead of the board's default")
            .child(
                div()
                    .child(bold("Off:"))
                    .child(huntaway_a11y::text(" the board handles this project's tasks itself (the start and merge prompts, and the Review tab's reviews, fix rounds and summaries). Workflows only run when you run one from a task.")),
            )
            .child(
                div()
                    .child(bold("On:"))
                    .child(huntaway_a11y::text(" tasks entering a column start the workflows that are on, which take them across the board. Columns no workflow has a step for keep the board's handling, but the Review tab's reviews and summaries become a workflow (unless one that's on reviews in In review already).")),
            );
        let mut out: Vec<AnyElement> = vec![
            div()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::alpha(theme::line(), 0.7))
                .bg(theme::alpha(theme::raised(), 0.4))
                .p(px(10.))
                .child(toggle_field(use_workflows, help))
                .a11y(Node::new(Role::Generic).attr("data-testid", "use-workflows"))
                .into_any_element(),
        ];
        let mut presets = div().flex().flex_wrap().gap(px(8.));
        for (i, p) in PRESETS.iter().enumerate() {
            let open = open.clone();
            let graph = p.graph(&source);
            let name = p.new_name();
            let replaces = p.replaces_board;
            presets = presets.child(
                Button::new(SharedString::from(format!("workflow-preset-{i}")))
                    .small()
                    .icon(Icon::Plus, 13.)
                    .label(if p.name == "Blank" {
                        "New workflow"
                    } else {
                        p.name
                    })
                    .when_some(p.hint, |b, h| b.title(h))
                    .on_click(move |_, window, cx| {
                        open(
                            Opened {
                                workflow: None,
                                name: name.clone(),
                                graph: graph.clone(),
                                replaces_board: replaces,
                            },
                            window,
                            cx,
                        )
                    }),
            );
        }
        out.push(presets.into_any_element());
        if let Some(list) = list.as_ref().filter(|l| !l.is_empty()) {
            let mut rows = div()
                .flex()
                .flex_col()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::alpha(theme::line(), 0.7));
            for (i, w) in list.iter().enumerate() {
                rows = rows.child(
                    div()
                        .when(i > 0, |d| {
                            d.border_t_1()
                                .border_color(theme::alpha(theme::line(), 0.7))
                        })
                        .child(self.workflow_row(w, &host, open.clone(), cx)),
                );
            }
            out.push(rows.into_any_element());
        }
        if list.as_ref().is_some_and(|l| l.is_empty()) {
            out.push(
                div()
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text("No workflows yet."))
                    .into_any_element(),
            );
        }
        if let Some(e) = failed {
            out.push(error_line(format!("Couldn't read the workflows: {e}.")).into_any_element());
        }
        if let Some(e) = self.action(CHANGE).error {
            out.push(error_line(e).into_any_element());
        }
        if let Some(e) = &state.read(cx).editor {
            out.push(e.clone().into_any_element());
        }
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(out)
                .into_any_element(),
        ]
    }

    /// A workflow's row: its switch, name and what it does, Edit and delete.
    fn workflow_row(
        &mut self,
        w: &Workflow,
        host: &str,
        open: OpenEditor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity().downgrade();
        let id = w.id.clone();
        let toggle = {
            let (this, id, host) = (this.clone(), id.clone(), host.to_string());
            Toggle::new(
                SharedString::from(format!("workflow-on-{id}")),
                w.enabled,
                div().hidden(),
            )
            .on_change(move |v, _, cx| {
                let _ = this.update(cx, |p, cx| {
                    p.mutate(
                        CHANGE,
                        &host,
                        "workflows.update",
                        json!({"id": id, "patch": {"enabled": v}}),
                        |_, _, _| {},
                        cx,
                    )
                });
            })
        };
        let edit = {
            let w = w.clone();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                open(
                    Opened {
                        name: w.name.clone(),
                        graph: w.graph.clone(),
                        workflow: Some(w.clone()),
                        replaces_board: false,
                    },
                    window,
                    cx,
                )
            })
        };
        let name_color: Hsla = if w.enabled {
            theme::fg().into()
        } else {
            theme::faint().into()
        };
        let name = div()
            .id(SharedString::from(format!("workflow-name-{id}")))
            // Chromium's 19.5 and 17.25px lines, which its rows round to 54px apart.
            .h(px(37.))
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .cursor_pointer()
            .on_click({
                let edit = edit.clone();
                move |_, window, cx| edit(window, cx)
            })
            .child(
                div()
                    .h(px(19.5))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(13.)
                    .text_color(name_color)
                    .child(
                        div()
                            .flex_none()
                            .child(icon(Icon::Workflow, 13., theme::muted())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .medium()
                            .child(huntaway_a11y::text(w.name.clone())),
                    ),
            )
            .child(
                div()
                    .h(px(17.25))
                    .min_w_0()
                    .truncate()
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(text::graph_text(&w.graph))),
            )
            .a11y(Node::new(Role::Button));
        let delete = {
            let (this, id, host, name) = (this, id.clone(), host.to_string(), w.name.clone());
            Button::new(SharedString::from(format!("workflow-delete-{id}")))
                .small()
                .ghost()
                .title("Delete")
                .icon(Icon::Trash2, 13.)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |p, cx| {
                        p.ask(
                            format!("Delete workflow {name}"),
                            format!(
                                "Delete the workflow \"{name}\"? Its runs stop, and their output goes from the tasks' tabs."
                            ),
                            "Delete workflow",
                            true,
                            host.clone(),
                            "workflows.delete",
                            json!({"id": id}),
                            cx,
                        )
                    });
                })
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(8.))
            .child(toggle)
            .child(name)
            .child(
                Button::new(SharedString::from(format!("workflow-edit-{id}")))
                    .small()
                    .ghost()
                    .label("Edit")
                    .on_click(move |_, window, cx| edit(window, cx)),
            )
            .child(delete)
            .into_any_element()
    }
}

/// A graph's JSON as `toJson` compares it (`JSON.stringify`).
pub(crate) fn same_graph(a: &WorkflowGraph, b: &WorkflowGraph) -> bool {
    serde_json::to_string(a).ok() == serde_json::to_string(b).ok()
}

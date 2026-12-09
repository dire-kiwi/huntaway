//! A project's settings (project/ProjectSettings.tsx, `/p/<id>/settings[/<tab>]`): its sections in groups down the
//! side, the open one beside them, and the bar that saves the fields changed (`projects.update` with only those, so a
//! change made meanwhile elsewhere to the others stays). A section with unsaved changes has a dot.
//!
//! The sections: General (project/GeneralTab.tsx), Agents (AgentsTab.tsx), Worktrees (WorktreesTab.tsx), Prompts
//! (PromptsTab.tsx: the prompts, and the system prompt as `projects.systemPrompt` gives it for a task), Review
//! (ReviewTab.tsx), Pull requests (PullRequestsTab.tsx), Status scripts (StatusScriptsTab.tsx) and Automations
//! (Automations.tsx: the crate's `automations` module, G5.3); Skills and MCP is project_tools.rs' (AgentTools.tsx).
//! The reviewers' and summarizers' own lists are reviewers.rs'; Workflows are G5.3's. Archive and Delete ask first, as on
//! the React page.

use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::Board;
use huntaway_client::query::QueryOptions;
use huntaway_editor::{InputEvent, InputStyle, TextArea, TextInput};
use huntaway_widgets::controls::{Button, Field, Toggle, toggle_field};
use huntaway_widgets::help::Help;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::window_controls;
use huntaway_widgets::{Icon, icon};
use serde_json::{Map, Value, json};

use super::host_page::PERMISSION_MODES;
use super::parts::{error_line, group, help_code, help_text, panel_heading, profile_config_label};
use super::reviewers::ReviewerForm as _;
use super::{SettingsPage, View, header};

/// What a project's forms hold before they're saved: the fields changed, over the project as it is.
#[derive(Default)]
pub struct Draft {
    pub project_id: String,
    pub edits: Map<String, Value>,
    pub saved: bool,
    pub move_repo: bool,
    pub discarded: bool,
}

/// A section of a project's settings: id, label, icon, the line under its heading, and the fields saved with Save
/// changes.
pub struct Section {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: Icon,
    pub description: &'static str,
    pub fields: &'static [&'static str],
}

pub const GROUPS: [&[Section]; 4] = [
    &[Section {
        id: "general",
        label: "General",
        icon: Icon::SlidersHorizontal,
        description: "The project's name, key and folder.",
        fields: &["name", "key", "repo_path", "group_name"],
    }],
    &[
        Section {
            id: "agents",
            label: "Agents",
            icon: Icon::Bot,
            description: "How the project's agents run. What's left unset follows the profile or the host.",
            fields: &[
                "model",
                "output_style",
                "claude_config_ids",
                "github_account",
                "permission_mode",
            ],
        },
        Section {
            id: "tools",
            label: "Skills and MCP",
            icon: Icon::Puzzle,
            description: "The skills and MCP servers the project's agents get. Saved as you change them.",
            fields: &[],
        },
    ],
    &[
        Section {
            id: "worktrees",
            label: "Worktrees",
            icon: Icon::GitBranch,
            description: "Where tasks do their work, and how a task's worktree is set up and removed.",
            fields: &[
                "base_branch",
                "use_worktrees",
                "worktrees_root",
                "copy_files",
                "link_folders",
                "setup_script",
                "teardown_script",
            ],
        },
        Section {
            id: "prompts",
            label: "Prompts",
            icon: Icon::MessageSquareText,
            description: "What the board tells agents as a task moves across it.",
            fields: &["start_prompt", "review_prompt", "merge_prompt"],
        },
        Section {
            id: "review",
            label: "Review",
            icon: Icon::ScanSearch,
            description: "Agents that review and summarise each task's changes.",
            fields: &[
                "auto_review",
                "review_rounds",
                "reviewers",
                "auto_summary",
                "summarizers",
            ],
        },
        Section {
            id: "pull-requests",
            label: "Pull requests",
            icon: Icon::GitPullRequest,
            description: "Each task's pull request, and when it's merged.",
            fields: &[
                "pull_requests",
                "watch_pull_requests",
                "pr_preview_url",
                "require_pr_approval",
                "merge_approval",
                "done_when_merged",
            ],
        },
    ],
    &[
        Section {
            id: "workflows",
            label: "Workflows",
            icon: Icon::Workflow,
            description: "A task's way across the board, drawn as steps. Saved as you change them.",
            fields: &[],
        },
        Section {
            id: "automations",
            label: "Automations",
            icon: Icon::Zap,
            description: "Create a task, or message one, on a schedule or from a webhook. Saved as you change them.",
            fields: &[],
        },
        Section {
            id: "scripts",
            label: "Status scripts",
            icon: Icon::SquareTerminal,
            description: "Run with bash when a task moves to another column.",
            fields: &["status_script", "status_scripts"],
        },
    ],
];

/// Whether an edit changes a field: a blank text is no value, as saving makes it (`sameValue`).
pub fn same_value(a: &Value, b: &Value) -> bool {
    let norm = |v: &Value| match v {
        Value::String(s) if s.is_empty() => Value::Null,
        v => v.clone(),
    };
    norm(a) == norm(b)
}

/// What Save changes sends for `edits` (`save`): blanks as none, and the repository's move when asked.
pub fn patch_of(
    edits: &Map<String, Value>,
    move_repo: bool,
    repo_changed: bool,
) -> Map<String, Value> {
    let mut patch = edits.clone();
    patch.remove("host_id");
    if repo_changed && move_repo {
        patch.insert("move_repo".into(), true.into());
    }
    let blank_null = |v: &Value, trim: bool| match v.as_str() {
        Some(s) if (if trim { s.trim() } else { s }).is_empty() => Value::Null,
        Some(s) if trim => s.trim().into(),
        _ => v.clone(),
    };
    for (k, trim) in [
        ("base_branch", false),
        ("model", false),
        ("output_style", true),
        ("group_name", true),
        ("github_account", false),
        ("pr_preview_url", true),
    ] {
        if let Some(v) = patch.get(k).cloned() {
            patch.insert(k.into(), blank_null(&v, trim));
        }
    }
    if let Some(v) = patch.get("claude_config_ids").cloned()
        && v.as_array().is_some_and(Vec::is_empty)
    {
        patch.insert("claude_config_ids".into(), Value::Null);
    }
    patch
}

/// The board's columns, for the status scripts (`STATUSES`): Backlog last, as the client lists them.
const STATUSES: [(&str, &str); 7] = [
    ("todo", "To do"),
    ("in_progress", "In progress"),
    ("needs_attention", "Needs attention"),
    ("in_review", "In review"),
    ("ready_for_merge", "Ready for merge"),
    ("done", "Done"),
    ("backlog", "Backlog"),
];

/// What Remove merged worktrees did with each done task's: removed, or kept and why.
fn merged_results(key: &str, results: &[Value]) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_px(12.)
        .children(results.iter().enumerate().map(|(i, r)| {
            let removed = r["removed"] == true;
            let detail = r["detail"].as_str().unwrap_or_default().to_string();
            let why = if removed {
                format!("removed, {detail}")
            } else {
                format!("kept: {detail}")
            };
            div()
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .mono()
                        .text_color(if removed {
                            tw::emerald_400()
                        } else {
                            theme::faint()
                        })
                        .child(huntaway_a11y::text(format!("{key}-{}", r["number"]))),
                )
                .child(div().min_w_0().truncate().child(huntaway_a11y::text(
                    r["title"].as_str().unwrap_or_default().to_string(),
                )))
                .child(
                    div()
                        .id(("merged-why", i))
                        .ml_auto()
                        .max_w(gpui::relative(0.55))
                        .flex_none()
                        .truncate()
                        .text_color(theme::faint())
                        .tooltip(huntaway_widgets::tooltip::text(detail.clone()))
                        .child(why.clone())
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Text)
                                .title(detail)
                                .text(why),
                        ),
                )
        }))
        .into_any_element()
}

impl SettingsPage {
    /// The project's fields as the form has them: the project as it is, with the edits over it.
    fn project_form(&self, project: &Value) -> Value {
        let mut form = project.clone();
        if let Value::Object(m) = &mut form {
            for (k, v) in &self.local.project.edits {
                m.insert(k.clone(), v.clone());
            }
        }
        form
    }

    fn set_field(&mut self, field: &str, value: Value, cx: &mut Context<Self>) {
        self.local.project.edits.insert(field.into(), value);
        self.local.project.saved = false;
        cx.notify();
    }

    /// A field's input, kept under its name; it shows the form's value, and edits the field as it's typed in.
    #[allow(clippy::too_many_arguments)]
    fn field_input(
        &mut self,
        field: &'static str,
        value: &str,
        placeholder: &str,
        mono: bool,
        rows: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        transform: fn(String) -> Value,
    ) -> Entity<TextInput> {
        let key = format!("project-{field}");
        let fresh = !self.inputs.contains_key(&key);
        let placeholder = placeholder.to_string();
        let input = if let Some(e) = self.inputs.get(&key) {
            e.clone()
        } else {
            let e = cx.new(|cx| {
                let mut style = if rows > 0 {
                    InputStyle::textarea()
                } else {
                    InputStyle::field()
                };
                if mono {
                    style.font_family = theme::MONO.into();
                }
                if rows > 0 {
                    style.min_lines = rows;
                    style.max_height = Some(style.line_height * rows as f32 + px(18.));
                }
                let base = if rows > 0 {
                    TextArea::new(window, cx)
                } else {
                    TextInput::new(window, cx)
                };
                let mut input = base
                    .with_style(style)
                    .with_text(value)
                    .with_placeholder(placeholder.clone());
                // A field shows its value from the start, as a browser's does.
                input.select(huntaway_editor::Selection::caret(0), cx);
                input
            });
            cx.observe(&e, |_, _, cx| cx.notify()).detach();
            self.inputs.insert(key, e.clone());
            e
        };
        if fresh {
            cx.subscribe(
                &input,
                move |p: &mut SettingsPage, input, e: &InputEvent, cx| {
                    if *e == InputEvent::Changed {
                        let v = transform(input.read(cx).text());
                        p.set_field(field, v, cx);
                    }
                },
            )
            .detach();
        } else if !self.local.project.edits.contains_key(field) {
            // Changed elsewhere (or saved, or discarded): the field follows the project.
            input.update(cx, |i, cx| i.follow(value, cx));
        }
        input
    }

    pub(super) fn render_project_settings(
        &mut self,
        project_id: &str,
        tab: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let board = self.client.board().get();
        let Some(item) = board
            .projects
            .iter()
            .chain(board.archived.iter())
            .find(|p| p.id == project_id)
            .cloned()
        else {
            return div()
                .p(px(32.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text("Project not found."))
                .into_any_element();
        };
        if self.local.project.project_id != project_id {
            self.local.project = Draft {
                project_id: project_id.into(),
                ..Default::default()
            };
        }
        let host = item.host_id.to_string();
        let project = serde_json::to_value(&*item.item).unwrap_or_default();
        let form = self.project_form(&project);
        let sections: Vec<&Section> = GROUPS.iter().flat_map(|g| g.iter()).collect();
        let current = sections
            .iter()
            .copied()
            .find(|s| Some(s.id) == tab)
            .unwrap_or(sections[0]);
        let edits = self.local.project.edits.clone();
        let changed = |k: &str| edits.get(k).is_some_and(|v| !same_value(v, &project[k]));
        let unsaved: Vec<&Section> = sections
            .iter()
            .copied()
            .filter(|s| s.fields.iter().any(|f| changed(f)))
            .collect();
        let narrow = huntaway_widgets::narrow(window);
        let this = cx.entity().downgrade();

        // The sections down the side, as the settings' tabs are.
        let mut items: Vec<(f32, AnyElement)> = Vec::new();
        for (i, group) in GROUPS.iter().enumerate() {
            if i > 0 {
                items.push((
                    17.,
                    div()
                        .pt(px(8.))
                        .px(px(10.))
                        .child(div().h(px(1.)).bg(theme::line()))
                        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Text))
                        .into_any_element(),
                ));
            }
            for s in group.iter() {
                let active = s.id == current.id;
                let (this, id, pid) = (this.clone(), s.id, project_id.to_string());
                let dirty = unsaved.iter().any(|u| u.id == s.id);
                items.push((
                    31.5,
                    div()
                        .id(SharedString::from(format!("project-tab-{}", s.id)))
                        .role(gpui::Role::Tab)
                        .aria_selected(active)
                        .child(huntaway_a11y::open(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Tab)
                                .selected(active)
                                .attr("id", format!("project-tab-{}", s.id))
                                .attr("aria-controls", "project-tab-panel"),
                        ))
                        .relative()
                        .size_full()
                        .rounded(px(6.))
                        .text_px(13.)
                        .line_height(px(19.))
                        .map(|d| {
                            if active {
                                d.bg(theme::raised()).text_color(theme::fg())
                            } else {
                                d.text_color(theme::muted())
                                    .hover(|s| s.bg(white(0.04)).text_color(theme::fg()))
                            }
                        })
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |p, cx| {
                                p.go(
                                    View::Project {
                                        project_id: pid.clone(),
                                        tab: Some(id.into()),
                                    },
                                    true,
                                    cx,
                                )
                            });
                        })
                        .child(
                            div()
                                .absolute()
                                .left(px(10.))
                                .top_0()
                                .bottom_0()
                                .flex()
                                .items_center()
                                .child(icon(
                                    s.icon,
                                    14.,
                                    if active {
                                        theme::accent()
                                    } else {
                                        theme::faint()
                                    },
                                )),
                        )
                        .child(div().absolute().left(px(32.)).top(px(6.)).child(sized_text(
                            window,
                            s.label,
                            theme::SANS,
                            13.,
                            FontWeight::NORMAL,
                        )))
                        .when(dirty, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(10.))
                                    .top_0()
                                    .bottom_0()
                                    .flex()
                                    .items_center()
                                    .child(
                                        super::parts::dot(6., theme::accent()).a11y(
                                            huntaway_a11y::Node::new(huntaway_a11y::Role::Text)
                                                .name("Unsaved changes")
                                                .title("Unsaved changes"),
                                        ),
                                    ),
                            )
                        })
                        .into_any_element(),
                ));
            }
        }
        let nav = div()
            .id("project-tabs")
            .flex_none()
            .w(px(192.))
            .child(super::parts::stack(0., 2., items))
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::TabList)
                    .name("Project settings")
                    .attr("aria-orientation", "vertical"),
            );

        let body: Vec<AnyElement> = match current.id {
            "general" => self.project_general(&board, &item, &project, &form, window, cx),
            "agents" => self.project_agents(&board, &host, &form, window, cx),
            "tools" => self.project_tools(&host, project_id, window, cx),
            "worktrees" => self.project_worktrees(&project, &form, window, cx),
            "prompts" => self.project_prompts(&host, project_id, &form, window, cx),
            "review" => self.project_review(&board, &host, &form, window, cx),
            "pull-requests" => self.project_pull_requests(&board, &form, window, cx),
            "scripts" => self.project_scripts(&form, window, cx),
            "automations" => self.project_automations(&item, window, cx),
            "workflows" => self.project_workflows(&item, window, cx),
            _ => vec![],
        };
        let help = match current.id {
            "prompts" => Some(help_text(&[
                "Each is the host's default until the project has its own. Agents can change them too, when you ask them.",
            ])),
            "scripts" => Some(vec![
                div()
                    .child(
                        huntaway_a11y::text("They run in the task's worktree (or the repository without one), e.g. to send a notification or clean up a finished build. Output shows in the task's thread."),
                    )
                    .into_any_element(),
                help_code(&[
                    (false, "Variables: "),
                    (true, "$IA_OLD_STATUS"),
                    (false, ", "),
                    (true, "$IA_NEW_STATUS"),
                    (false, " (e.g. in_review), "),
                    (true, "$IA_TASK_KEY"),
                    (false, ", "),
                    (true, "$IA_TASK_TITLE"),
                    (false, ", "),
                    (true, "$IA_RESOLUTION"),
                    (false, ", "),
                    (true, "$IA_PR_URL"),
                    (false, " and the setup script's."),
                ]),
            ]),
            "workflows" => Some(help_text(&[
                "Each column step is a column: a task entering it has its agent sent the column's prompt, and once that work is done the steps after it run (checks, agents that review or report in tabs of the task, pull requests, messages to the task's agent, and the next column).",
                "Board's default is what the board does without workflows, as one to change. Workflows in the guide explains each step.",
            ])),
            _ => None,
        };
        let panel = div()
            .id("project-tab-panel")
            .role(gpui::Role::TabPanel)
            .child(huntaway_a11y::open(
                huntaway_a11y::Node::new(huntaway_a11y::Role::TabPanel)
                    .attr("id", "project-tab-panel"),
            ))
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(panel_heading(
                current.label,
                Some(current.description.into()),
                help,
                false,
                vec![],
            ))
            .children(body);

        // The save bar: on the sections saved with it, and on the others while there's something to save.
        let show_save = !current.fields.is_empty() || !unsaved.is_empty();
        let saving = self.action(super::PROJECT_SAVE);
        let err = if self.local.project.discarded {
            None
        } else {
            saving.error.clone()
        };
        let footer = show_save.then(|| {
            let (save, discard) = (this.clone(), this.clone());
            let names: Vec<&str> = unsaved.iter().map(|s| s.label).collect();
            div()
                .flex_none()
                .border_t_1()
                .border_color(theme::line())
                .child(
                    div()
                        .mx_auto()
                        .max_w(px(896.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .pr(px(24.))
                        .pl(px(if narrow { 16. } else { 256. }))
                        .py(px(12.))
                        .child(
                            Button::new("project-save")
                                .primary()
                                .disabled(saving.busy || unsaved.is_empty())
                                .when(saving.busy, |b| {
                                    b.child(huntaway_widgets::loading::spinner(13., theme::fg()))
                                })
                                .label("Save changes")
                                .on_click(move |_, _, cx| {
                                    let _ = save.update(cx, |p, cx| p.save_project(cx));
                                }),
                        )
                        .when(!unsaved.is_empty(), |d| {
                            d.child(
                                Button::new("project-discard")
                                    .ghost()
                                    .disabled(saving.busy)
                                    .label("Discard")
                                    .on_click(move |_, _, cx| {
                                        let _ = discard.update(cx, |p, cx| {
                                            p.local.project.edits.clear();
                                            p.local.project.move_repo = false;
                                            p.local.project.discarded = true;
                                            p.local.project.saved = false;
                                            cx.notify();
                                        });
                                    }),
                            )
                        })
                        .map(|d| {
                            if let Some(e) = err {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .text_tw_xs()
                                        .text_color(tw::red_400())
                                        .child(huntaway_a11y::text(e)),
                                )
                            } else if !names.is_empty() {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_px(12.)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(format!(
                                            "Unsaved changes in {}",
                                            names.join(", ")
                                        ))),
                                )
                            } else if self.local.project.saved {
                                d.child(
                                    div()
                                        .text_px(12.)
                                        .text_color(tw::emerald_400())
                                        .child(huntaway_a11y::text("Saved")),
                                )
                            } else {
                                d
                            }
                        }),
                )
        });

        let board_link = {
            let (this, pid) = (this.clone(), project_id.to_string());
            div()
                .id("project-board-link")
                .text_px(12.5)
                .text_color(theme::muted())
                .hover(|s| s.text_color(theme::fg()))
                .child(huntaway_a11y::text(item.name.clone()))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |p, _| {
                        if let Some(r) = &p.router {
                            r.go(&huntaway_client::route::Route::Board {
                                project_id: pid.clone(),
                            });
                        }
                    });
                })
                .child(window_controls::no_drag())
        };
        huntaway_widgets::text::page(div())
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::bg())
            .child(
                header(
                    window,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(board_link)
                        .child(
                            div()
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("/")),
                        )
                        .child(
                            div()
                                .text_px(14.)
                                .semibold()
                                .child(huntaway_a11y::text("Settings")),
                        ),
                )
                .children(window_controls::bar_end(20.)),
            )
            .child(
                div()
                    .id("project-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .mx_auto()
                            .max_w(px(896.))
                            .flex()
                            .map(|d| {
                                if narrow {
                                    d.flex_col().gap(px(16.)).p(px(16.))
                                } else {
                                    d.gap(px(40.)).p(px(24.))
                                }
                            })
                            .child(nav)
                            .child(panel),
                    ),
            )
            .children(footer)
            .into_any_element()
    }

    fn save_project(&mut self, cx: &mut Context<Self>) {
        let board = self.client.board().get();
        let pid = self.local.project.project_id.clone();
        let Some(item) = board
            .projects
            .iter()
            .chain(board.archived.iter())
            .find(|p| p.id == pid)
            .cloned()
        else {
            return;
        };
        let edits = self.local.project.edits.clone();
        let repo_changed = edits
            .get("repo_path")
            .and_then(Value::as_str)
            .is_some_and(|r| r.trim() != item.repo_path);
        let patch = patch_of(&edits, self.local.project.move_repo, repo_changed);
        self.local.project.discarded = false;
        let host = item.host_id.to_string();
        self.mutate(
            super::PROJECT_SAVE,
            &host,
            "projects.update",
            json!({"id": pid, "patch": patch}),
            move |p, r, _| {
                if r.is_ok() {
                    // Keeps anything changed while it was saving.
                    p.local.project.edits.retain(|k, v| edits.get(k) != Some(v));
                    p.local.project.move_repo = false;
                    p.local.project.saved = true;
                }
            },
            cx,
        );
    }

    fn project_general(
        &mut self,
        board: &Board,
        item: &huntaway_client::board::HostItem<huntaway_protocol::domain::Project>,
        project: &Value,
        form: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = |k: &str| form[k].as_str().unwrap_or_default().to_string();
        let name = self.field_input("name", &s("name"), "", false, 0, window, cx, Value::from);
        let key = self.field_input("key", &s("key"), "", false, 0, window, cx, |v| {
            v.to_uppercase().into()
        });
        key.update(cx, |i, cx| {
            let t = i.text();
            if t != t.to_uppercase() {
                i.set_text(&t.to_uppercase(), cx);
            }
            if t.chars().count() > 10 {
                i.set_text(&t.chars().take(10).collect::<String>(), cx);
            }
        });
        let group_input = self.field_input(
            "group_name",
            &s("group_name"),
            "No group",
            false,
            0,
            window,
            cx,
            Value::from,
        );
        let repo = self.field_input(
            "repo_path",
            &s("repo_path"),
            "",
            true,
            0,
            window,
            cx,
            Value::from,
        );
        let scratch = self.field_input(
            "scratch_path",
            &s("scratch_path"),
            "",
            true,
            0,
            window,
            cx,
            |_| Value::Null,
        );
        scratch.update(cx, |i, cx| i.set_read_only(true, cx));
        let former: Vec<String> = item.former_keys.clone();
        let key_changed = form["key"] != project["key"] || !former.is_empty();
        let repo_changed =
            form["repo_path"].as_str().map(str::trim) != project["repo_path"].as_str();
        let move_repo = self.local.project.move_repo;
        let this = cx.entity().downgrade();
        let _ = board;
        let mut former_rev = former.clone();
        former_rev.reverse();
        let repo_hint = (repo_changed && move_repo).then(|| {
            format!(
                "The folder moves here from {}. Stop the project's agents first.",
                project["repo_path"].as_str().unwrap_or_default()
            )
        });
        let (archive, delete) = (this.clone(), this.clone());
        let (pid_a, pid_d, host_a, name_a) = (
            item.id.clone(),
            item.id.clone(),
            item.host_id.to_string(),
            item.name.clone(),
        );
        let host_d = host_a.clone();
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(div().flex_1().min_w_0().child(Field::new("Name").child(name)))
                        .child(div().w(px(120.)).flex_none().child(Field::new("Key").child(key))),
                )
                .when(key_changed, |d| {
                    d.child(div().text_tw_xs().text_color(theme::faint()).child(huntaway_a11y::text(format!(
                        "Task keys change with the key. Old ones still find their tasks{}.",
                        if former.is_empty() { String::new() } else { format!(" ({})", former_rev.join(", ")) }
                    ))))
                })
                .into_any_element(),
            Field::new("Group")
                .help(Help::new("help-group", "Group").children(help_text(&[
                    "Projects in a group are together on the sidebar, and the group has a board of all their tasks.",
                ])))
                // Its `<datalist>` after it: `space-y-1.5` puts 6px under the input.
                .child(div().pb(px(6.)).child(group_input))
                .into_any_element(),
            group(
                "Folders",
                None,
                vec![
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child({
                            let f = Field::new("Repository path")
                                .help(Help::new("help-repo", "Repository path").children(help_text(&[
                                    "Change it when the project's folder has moved: it must be the same repository, and task worktrees are reconnected to it. Or have the board move the folder there.",
                                ])))
                                .child(repo);
                            match repo_hint {
                                Some(h) => f.hint(h),
                                None => f,
                            }
                        })
                        .when(repo_changed, |d| {
                            let this = this.clone();
                            d.child(Toggle::new("move-repo", move_repo, "Move the folder there").on_change(move |v, _, cx| {
                                let _ = this.update(cx, |p, cx| {
                                    p.local.project.move_repo = v;
                                    cx.notify();
                                });
                            }))
                        })
                        .into_any_element(),
                    Field::new("Scratch folder").child(scratch).into_any_element(),
                ],
            )
            .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .rounded(px(12.))
                .border_1()
                .border_color(theme::alpha(tw::red_500(), 0.3))
                .p(px(16.))
                .child(div().text_px(13.).semibold().child(huntaway_a11y::text("Danger zone")))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(div().flex_1().text_px(12.).text_color(theme::faint()).child(
                            huntaway_a11y::text("Off the board until it's unarchived in Settings. Everything is kept."),
                        ))
                        .child(Button::new("archive-project").icon(Icon::Archive, 13.).label("Archive project").on_click(
                            move |_, _, cx| {
                                let _ = archive.update(cx, |p, cx| {
                                    p.ask(
                                        format!("Archive {name_a}"),
                                        "The project goes off the board: out of the sidebar, the inbox and its group, and agents can't add tasks to it. Its tasks, worktrees and branches are kept. To bring it back, unarchive it in Settings → Archived projects.",
                                        "Archive project",
                                        false,
                                        host_a.clone(),
                                        "projects.update",
                                        json!({"id": pid_a, "patch": {"archived": true}}),
                                        cx,
                                    )
                                });
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_1()
                                .text_px(12.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text("Deletes its tasks, their threads and their worktrees.")),
                        )
                        .child(Button::new("delete-project").danger().icon(Icon::Trash2, 13.).label("Delete project").on_click(
                            move |_, _, cx| {
                                let _ = delete.update(cx, |p, cx| {
                                    p.ask_then(
                                        "Delete project",
                                        "This deletes the project, its tasks and their threads, and removes their worktrees. Task branches stay in the repository.",
                                        "Delete project",
                                        true,
                                        host_d.clone(),
                                        "projects.delete",
                                        json!({"id": pid_d}),
                                        |p, _| {
                                            if let Some(r) = &p.router {
                                                r.navigate("/", true);
                                            }
                                        },
                                        cx,
                                    )
                                });
                            },
                        )),
                )
                .into_any_element(),
        ]
    }

    fn project_agents(
        &mut self,
        board: &Board,
        host: &str,
        form: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *host && Some(p.id.as_str()) == form["profile_id"].as_str())
            .cloned();
        let label = profile.as_ref().map_or(String::new(), |p| {
            profile_config_label(board, host, &p.claude_config_ids)
        });
        let own = !form["claude_config_ids"].is_null();
        let this = cx.entity().downgrade();
        let model = self.field_input(
            "model",
            form["model"].as_str().unwrap_or(""),
            "The profile's default",
            false,
            0,
            window,
            cx,
            Value::from,
        );
        let style_placeholder = format!(
            "The profile's ({})",
            profile
                .as_ref()
                .and_then(|p| p.default_output_style.clone().flatten())
                .filter(|s| !s.is_empty())
                .unwrap_or("Claude Code's settings".into())
        );
        let style = self.field_input(
            "output_style",
            form["output_style"].as_str().unwrap_or(""),
            "",
            false,
            0,
            window,
            cx,
            Value::from,
        );
        style.update(cx, |i, cx| i.set_placeholder(style_placeholder, cx));
        let host_mode = board
            .host_settings
            .get(host)
            .and_then(|s| s.default_permission_mode)
            .and_then(|m| serde_json::to_value(m).ok())
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_else(|| "default".into());
        let modes: [(&str, &str, &str); 6] = [
            ("default", "Ask", "Approve each tool call in the thread"),
            (
                "acceptEdits",
                "Accept edits",
                "Approve file edits automatically, ask for the rest",
            ),
            (
                "auto",
                "Auto",
                "Claude's classifier approves routine actions and blocks risky ones",
            ),
            (
                "plan",
                "Plan",
                "Explore read-only and propose a plan for approval first",
            ),
            (
                "dontAsk",
                "Don't ask",
                "Never prompt; deny anything not already allowed",
            ),
            (
                "bypassPermissions",
                "Bypass",
                "Approve everything without asking",
            ),
        ];
        let _ = PERMISSION_MODES;
        let host_label = modes.iter().find(|m| m.0 == host_mode).map_or("", |m| m.1);
        let mut mode_options = vec![SelectOption::new(
            "",
            format!("The host's default ({host_label})"),
        )];
        mode_options.extend(
            modes
                .iter()
                .map(|(id, l, d)| SelectOption::new(*id, format!("{l} — {d}"))),
        );
        let set = |field: &'static str| {
            let this = this.clone();
            move |v: Value, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| p.set_field(field, v, cx));
            }
        };
        let (set_ids, set_mode, set_gh) = (
            set("claude_config_ids"),
            set("permission_mode"),
            set("github_account"),
        );
        let profile_ids = profile
            .as_ref()
            .map(|p| p.claude_config_ids.clone())
            .unwrap_or_default();
        let configs_select = Select::new(
            "project-configs",
            if own { "own" } else { "profile" },
            vec![
                SelectOption::new("profile", format!("The profile's ({label})")),
                SelectOption::new("own", "This project's own"),
            ],
        )
        .map(super::parts::select_style)
        .on_change(move |v, _, cx| {
            set_ids(
                if v.as_ref() == "own" {
                    json!(profile_ids)
                } else {
                    Value::Null
                },
                cx,
            )
        });
        let picked: Vec<String> = form["claude_config_ids"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let configs: Vec<_> = board
            .claude_configs
            .iter()
            .filter(|c| *c.host_id == *host)
            .map(|c| (*c.item).clone())
            .collect();
        let picker = own.then(|| {
            let this = this.clone();
            let mut rows: Vec<_> = picked
                .iter()
                .filter_map(|id| configs.iter().find(|c| &c.id == id))
                .collect();
            rows.extend(configs.iter().filter(|c| !picked.contains(&c.id)));
            div()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .children(rows.into_iter().enumerate().map(|(n, c)| {
                    let on = picked.contains(&c.id);
                    let (this, id, picked) = (this.clone(), c.id.clone(), picked.clone());
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(6.))
                        .text_px(12.5)
                        .when(n > 0, |d| d.border_t_1().border_color(theme::line()))
                        .child(
                            huntaway_widgets::controls::Checkbox::new(
                                SharedString::from(format!("project-config-{}", c.id)),
                                on,
                            )
                            .on_change(move |v, _, cx| {
                                let next: Vec<String> = if v {
                                    picked.iter().cloned().chain([id.clone()]).collect()
                                } else {
                                    picked.iter().filter(|x| **x != id).cloned().collect()
                                };
                                let _ = this.update(cx, |p, cx| {
                                    p.set_field("claude_config_ids", json!(next), cx)
                                });
                            }),
                        )
                        .child(
                            div()
                                .when(!on, |d| d.text_color(theme::muted()))
                                .child(huntaway_a11y::text(c.name.clone())),
                        )
                        .children(super::configs::agent_badge(c))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .mono()
                                .text_px(11.)
                                .text_color(theme::faint())
                                .child(super::configs::config_dir(c)),
                        )
                }))
        });
        // gh's accounts on the host.
        let accounts = self
            .query(
                host,
                "profiles.githubAccounts",
                Value::Null,
                QueryOptions::default(),
                cx,
            )
            .value
            .and_then(Result::ok)
            .and_then(|v| v["accounts"].as_array().cloned())
            .unwrap_or_default();
        let active = accounts
            .iter()
            .find(|a| {
                a["active"].as_bool() == Some(true) && a["host"].as_str() == Some("github.com")
            })
            .or_else(|| {
                accounts
                    .iter()
                    .find(|a| a["active"].as_bool() == Some(true))
            })
            .and_then(|a| a["account"].as_str())
            .map(String::from);
        let profile_gh = profile
            .as_ref()
            .and_then(|p| p.github_account.clone())
            .filter(|a| !a.is_empty());
        let inherit = format!(
            "The profile's ({})",
            profile_gh.unwrap_or_else(|| match &active {
                Some(a) => format!("gh's active account, {a}"),
                None => "gh's active account".into(),
            })
        );
        let gh_value = form["github_account"].as_str().unwrap_or("").to_string();
        let mut gh_options = vec![SelectOption::new("", inherit)];
        gh_options.extend(accounts.iter().filter_map(|a| {
            let account = a["account"].as_str()?;
            Some(SelectOption::new(
                account.to_string(),
                format!(
                    "{account}{}",
                    if a["ok"].as_bool() == Some(false) {
                        " (login not working)"
                    } else {
                        ""
                    }
                ),
            ))
        }));
        if !gh_value.is_empty()
            && !accounts
                .iter()
                .any(|a| a["account"].as_str() == Some(&gh_value))
        {
            gh_options.push(SelectOption::new(
                gh_value.clone(),
                format!("{gh_value} (not signed in to gh)"),
            ));
        }
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    Field::new("Agent configs")
                        .help(Help::new("help-project-configs", "Agent configs").children(help_text(&[
                            "The configs new tasks pick from. With more than one, a new task asks which, starting with the default.",
                        ])))
                        .child(configs_select),
                )
                .children(picker)
                .into_any_element(),
            Field::new("Model").child(model).into_any_element(),
            Field::new("Output style")
                .help(Help::new("help-project-style", "Output style").child(help_code(&[
                    (false, "How the project's Claude agents write their replies (Claude Code's "),
                    (true, "/output-style"),
                    (false, "), unless a task picks its own with "),
                    (true, "/output-style"),
                    (false, ". Review threads keep Claude Code's. Blank follows the profile."),
                ])))
                .child(div().pb(px(6.)).child(style))
                .into_any_element(),
            Field::new("Permission mode")
                .help(Help::new("help-project-mode", "Permission mode").children(help_text(&[
                    "What agents may do without asking. With Ask, tool approvals show in the thread and flag the task as needing attention.",
                ])))
                .child(
                    Select::new("project-mode", form["permission_mode"].as_str().unwrap_or("").to_string(), mode_options)
                        .map(super::parts::select_style)
                        .on_change(move |v, _, cx| set_mode(if v.is_empty() { Value::Null } else { v.to_string().into() }, cx)),
                )
                .into_any_element(),
            Field::new("GitHub account")
                .help(Help::new("help-project-gh", "GitHub account").children(help_text(&[
                    "The account the project's agents act as on GitHub, through their gh tools.",
                ])))
                .child(
                    Select::new("project-gh", gh_value, gh_options)
                        .map(super::parts::select_style)
                        .on_change(move |v, _, cx| set_gh(if v.is_empty() { Value::Null } else { v.to_string().into() }, cx)),
                )
                .into_any_element(),
        ]
    }

    fn project_worktrees(
        &mut self,
        project: &Value,
        form: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = |k: &str| form[k].as_str().unwrap_or_default().to_string();
        let this = cx.entity().downgrade();
        let base = self.field_input(
            "base_branch",
            &s("base_branch"),
            "current HEAD",
            true,
            0,
            window,
            cx,
            Value::from,
        );
        let root = self.field_input(
            "worktrees_root",
            &s("worktrees_root"),
            "",
            true,
            0,
            window,
            cx,
            Value::from,
        );
        let copy = self.field_input(
            "copy_files",
            &s("copy_files"),
            ".env\n/config/*.local.json",
            true,
            4,
            window,
            cx,
            Value::from,
        );
        let link = self.field_input(
            "link_folders",
            &s("link_folders"),
            "node_modules\nmodels/cache",
            true,
            4,
            window,
            cx,
            Value::from,
        );
        let setup = self.field_input(
            "setup_script",
            &s("setup_script"),
            "npm install",
            true,
            5,
            window,
            cx,
            Value::from,
        );
        let teardown = self.field_input(
            "teardown_script",
            &s("teardown_script"),
            "docker compose down",
            true,
            3,
            window,
            cx,
            Value::from,
        );
        let use_worktrees = form["use_worktrees"].as_bool() == Some(true);
        let is_git = project["is_git"].as_bool() == Some(true);
        let remove = self.action("remove-merged");
        let results = self.local.merged_results.clone();
        let host = self
            .client
            .board()
            .get()
            .projects
            .iter()
            .find(|p| Some(p.id.as_str()) == project["id"].as_str())
            .map(|p| p.host_id.to_string());
        let pid = project["id"].as_str().unwrap_or_default().to_string();
        let (t1, t2) = (this.clone(), this.clone());
        vec![
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(Toggle::new("use-worktrees", use_worktrees, "New tasks use their own git worktree").on_change(move |v, _, cx| {
                    let _ = t1.update(cx, |p, cx| p.set_field("use_worktrees", v.into(), cx));
                }))
                .when(!is_git && use_worktrees, |d| {
                    d.child(div().text_px(12.).text_color(theme::faint()).child(
                        huntaway_a11y::text("The folder isn't a git repository yet. New tasks get worktrees once it is."),
                    ))
                })
                .into_any_element(),
            div()
                .flex()
                .gap(px(12.))
                .child(
                    div().flex_1().min_w_0().child(
                        Field::new("Base branch")
                            .help(Help::new("help-base", "Base branch").children(help_text(&["The branch new tasks' branches start from."])))
                            .child(base),
                    ),
                )
                .child(div().flex_1().min_w_0().child(Field::new("Worktrees folder").child(root)))
                .into_any_element(),
            group(
                "New worktrees",
                None,
                vec![
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(
                            div().flex_1().min_w_0().child(
                                Field::new("Files to copy")
                                    .help(Help::new("help-copy", "Files to copy").child(help_code(&[
                                        (false, "Git-ignored files copied from the repository into each new worktree, before the setup script. One .gitignore-style pattern per line: "),
                                        (true, ".env"),
                                        (false, " at any depth, "),
                                        (true, "/.env"),
                                        (false, " only at the top. A "),
                                        (true, ".worktreeinclude"),
                                        (false, " in the repository is read too."),
                                    ])))
                                    .child(under_textarea(copy)),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Field::new("Folders to link")
                                    .help(Help::new("help-link", "Folders to link").children(help_text(&[
                                        "Git-ignored folders linked into each new worktree instead of copied, one path per line. Changes made through a link change the original.",
                                    ])))
                                    .child(under_textarea(link)),
                            ),
                        )
                        .into_any_element(),
                    Field::new("Setup script")
                        .help(Help::new("help-setup", "Setup script").child(help_code(&[
                            (false, "Runs with bash in each new worktree, e.g. to install dependencies. Variables: "),
                            (true, "$IA_REPO_PATH"),
                            (false, ", "),
                            (true, "$IA_WORKTREE_PATH"),
                            (false, ", "),
                            (true, "$IA_BRANCH"),
                            (false, ", "),
                            (true, "$IA_TASK_ID"),
                            (false, ", "),
                            (true, "$IA_TASK_NUMBER"),
                            (false, ", "),
                            (true, "$IA_PROJECT_KEY"),
                            (false, "."),
                        ])))
                        .child(under_textarea(setup))
                        .into_any_element(),
                ],
            )
            .into_any_element(),
            group(
                "Removing worktrees",
                None,
                vec![
                    Field::new("Teardown script")
                        .help(Help::new("help-teardown", "Teardown script").children(help_text(&[
                            "Runs in a worktree before it's removed, e.g. to stop dev servers or drop a database.",
                        ])))
                        .child(under_textarea(teardown))
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    Button::new("remove-merged")
                                        .small()
                                        .disabled(remove.busy)
                                        .when(remove.busy, |b| b.child(huntaway_widgets::loading::spinner(12., theme::fg())))
                                        .label("Remove merged worktrees")
                                        .on_click(move |_, _, cx| {
                                            let Some(host) = host.clone() else { return };
                                            let _ = t2.update(cx, |p, cx| {
                                                p.mutate(
                                                    "remove-merged",
                                                    &host,
                                                    "projects.removeMergedWorktrees",
                                                    json!({"id": pid}),
                                                    |p, r, _| {
                                                        if let Ok(v) = r {
                                                            p.local.merged_results = v.as_array().cloned();
                                                        }
                                                    },
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                                .child(Help::new("help-remove-merged", "Remove merged worktrees").children(help_text(&[
                                    "Removes the worktrees of done tasks whose work is merged and that have nothing uncommitted or untracked. The tasks and their branches are kept, and a worktree is set up again if its task's agent runs again.",
                                ])))
                                .children(results.as_ref().map(|r| {
                                    let removed = r.iter().filter(|x| x["removed"].as_bool() == Some(true)).count();
                                    div().text_px(12.).text_color(theme::muted()).child(huntaway_a11y::text(if r.is_empty() {
                                        "No done tasks have worktrees.".to_string()
                                    } else {
                                        format!("Removed {removed}, kept {}.", r.len() - removed)
                                    }))
                                })),
                        )
                        .children(remove.error.map(error_line))
                        .children(
                            results
                                .filter(|r| !r.is_empty())
                                .map(|r| merged_results(form["key"].as_str().unwrap_or_default(), &r)),
                        )
                        .into_any_element(),
                ],
            )
            .into_any_element(),
        ]
    }

    fn project_prompts(
        &mut self,
        host: &str,
        project_id: &str,
        form: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let read = self.query(
            host,
            "host.defaultPrompts",
            Value::Null,
            QueryOptions::default(),
            cx,
        );
        let defaults = read.value.clone().and_then(Result::ok);
        let err = read.value.and_then(|r| r.err()).map(|e| e.to_string());
        let prompts: [(&'static str, &str, &str); 3] = [
            (
                "start_prompt",
                "Start prompt",
                "Sent to a task's agent when the task starts (In progress), after its title and description.",
            ),
            (
                "review_prompt",
                "Review prompt",
                "What a reviewer looks for (In review), when reviews are on. The board adds where the changes are and how to report the verdict.",
            ),
            (
                "merge_prompt",
                "Merge prompt",
                "How the agent merges (Ready for merge). The board adds which branch to merge into which, and moving the task to Done.",
            ),
        ];
        let this = cx.entity().downgrade();
        let mut list: Vec<AnyElement> = Vec::new();
        if let Some(e) = err {
            list.push(
                error_line(format!("Couldn't load the default prompts: {e}")).into_any_element(),
            );
        }
        if let Some(d) = &defaults {
            for (field, label, help) in prompts {
                let own = form[field].as_str().map(String::from);
                let default = d[field].as_str().unwrap_or_default().to_string();
                let custom = own.is_some();
                let text = own.clone().unwrap_or(default.clone());
                let input = self.prompt_input(field, label, &text, &default, window, cx);
                let this = this.clone();
                list.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_tw_xs()
                                        .medium()
                                        .text_color(theme::muted())
                                        .child(huntaway_a11y::text(label)),
                                )
                                .child(
                                    Help::new(SharedString::from(format!("help-{field}")), label)
                                        .child(div().child(huntaway_a11y::text(help))),
                                )
                                .child(
                                    div()
                                        .ml(px(2.))
                                        .rounded(px(4.))
                                        .px(px(6.))
                                        .text_px(11.)
                                        .line_height(px(16.5))
                                        .map(|d| {
                                            if custom {
                                                d.bg(theme::alpha(theme::accent(), 0.15))
                                                    .text_color(theme::accent())
                                            } else {
                                                d.bg(theme::line()).text_color(theme::faint())
                                            }
                                        })
                                        .child(if custom { "Custom" } else { "Default" }),
                                )
                                .when(custom, |d| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!("reset-{field}")))
                                            .ml_auto()
                                            .text_px(12.)
                                            .text_color(theme::muted())
                                            .hover(|s| s.text_color(theme::fg()))
                                            .child(huntaway_a11y::text("Reset to default"))
                                            .on_click(move |_, _, cx| {
                                                let _ = this.update(cx, |p, cx| {
                                                    p.set_field(field, Value::Null, cx);
                                                });
                                            }),
                                    )
                                })
                                .into_any_element(),
                        )
                        .child(under_textarea(input))
                        .into_any_element(),
                );
            }
        }
        // The system prompt a new thread in the project gets, for the options picked here (`SystemPromptPreview`).
        let sp = self.local.system_prompt.clone();
        let saved_worktrees =
            form["use_worktrees"].as_bool() == Some(true) && form["is_git"].as_bool() == Some(true);
        let worktrees = sp.worktree.unwrap_or(saved_worktrees);
        let mut options = serde_json::Map::new();
        options.insert("type".into(), sp.kind.clone().into());
        options.insert("labels".into(), json!(sp.labels));
        if sp.kind == "task" {
            options.insert("worktree".into(), worktrees.into());
        }
        if let Some(r) = &sp.runtime {
            options.insert("runtime".into(), r.clone().into());
        }
        if let Some(plan) = sp.plan {
            options.insert(
                "permission_mode".into(),
                if plan { "plan" } else { "default" }.into(),
            );
        }
        let preview = self.query(
            host,
            "projects.systemPrompt",
            json!({"id": project_id, "options": options}),
            QueryOptions::default(),
            cx,
        );
        let preview_err = preview
            .value
            .clone()
            .and_then(|r| r.err())
            .map(|e| e.to_string());
        // The last preview stays while other options are read.
        if let Some(v) = preview.value.clone().and_then(Result::ok) {
            self.local.system_prompt_shown = Some(v);
        }
        let shown = self.local.system_prompt_shown.clone();
        let text = shown
            .as_ref()
            .and_then(|v| v["text"].as_str().map(String::from));
        let runtime = sp
            .runtime
            .clone()
            .or_else(|| {
                shown
                    .as_ref()
                    .and_then(|v| v["runtime"].as_str().map(String::from))
            })
            .unwrap_or_else(|| "claude".into());
        let set = {
            let this = this.clone();
            move |f: Box<dyn Fn(&mut super::parts::SystemPromptOptions)>, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| {
                    f(&mut p.local.system_prompt);
                    cx.notify();
                });
            }
        };
        let (s1, s2, s3, s4) = (set.clone(), set.clone(), set.clone(), set.clone());
        const LABELS: [&str; 3] = ["plan", "artifact", "diagram"];
        let plan_on = sp.plan.unwrap_or_else(|| {
            shown
                .as_ref()
                .is_some_and(|v| v["permission_mode"] == "plan")
        });
        let picks = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.))
            .gap_y(px(8.))
            .child(
                Select::new(
                    "sp-type",
                    sp.kind.clone(),
                    vec![
                        SelectOption::new("task", "Task"),
                        SelectOption::new("scratch", "Scratch task"),
                    ],
                )
                .aria_label("Type")
                .map(super::parts::small_select_style)
                .on_change(move |v, _, cx| {
                    let v = if v.as_ref() == "scratch" {
                        "scratch"
                    } else {
                        "task"
                    };
                    s1(Box::new(move |o| o.kind = v.into()), cx)
                }),
            )
            .child(
                Select::new(
                    "sp-agent",
                    runtime.clone(),
                    super::configs::AGENTS
                        .iter()
                        .map(|a| SelectOption::new(a.wire, a.label))
                        .collect(),
                )
                .aria_label("Agent")
                .map(super::parts::small_select_style)
                .on_change(move |v, _, cx| {
                    let v = v.to_string();
                    s2(Box::new(move |o| o.runtime = Some(v.clone())), cx)
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(LABELS.iter().map(|l| {
                        let on = sp.labels.iter().any(|x| x == l);
                        let set = set.clone();
                        div()
                            .id(SharedString::from(format!("sp-label-{l}")))
                            .rounded(px(6.))
                            .border_1()
                            .px(px(8.))
                            .py(px(2.))
                            .text_px(12.)
                            .map(|d| {
                                if on {
                                    d.border_color(theme::alpha(theme::accent(), 0.5))
                                        .bg(theme::alpha(theme::accent(), 0.15))
                                        .text_color(theme::accent())
                                } else {
                                    d.border_color(theme::line())
                                        .text_color(theme::muted())
                                        .hover(|s| s.text_color(theme::fg()))
                                }
                            })
                            .child(*l)
                            .on_click(move |_, _, cx| {
                                set(
                                    Box::new(move |o| {
                                        let mut next: Vec<String> = o.labels.clone();
                                        if on {
                                            next.retain(|x| x != l);
                                        } else {
                                            next.push(l.to_string());
                                        }
                                        // In the labels' order.
                                        o.labels = LABELS
                                            .iter()
                                            .filter(|x| next.iter().any(|n| n == *x))
                                            .map(|x| x.to_string())
                                            .collect();
                                    }),
                                    cx,
                                )
                            })
                    })),
            )
            .when(sp.kind == "task", |d| {
                d.child(
                    Toggle::new("sp-worktree", worktrees, "Own worktree")
                        .on_change(move |v, _, cx| s3(Box::new(move |o| o.worktree = Some(v)), cx)),
                )
            })
            .when(runtime != "claude", |d| {
                d.child(
                    Toggle::new("sp-plan", plan_on, "Plan mode")
                        .on_change(move |v, _, cx| s4(Box::new(move |o| o.plan = Some(v)), cx)),
                )
            });
        vec![
            div().flex().flex_col().gap(px(20.)).children(list).into_any_element(),
            group(
                "System prompt",
                Some(help_text(&[
                    "What the board adds to the agent's own system prompt for a new thread in this project, with the options picked here and the project's saved settings. It's for the project's next task number, with a placeholder title and id, and isn't editable.",
                ])),
                vec![
                    picks.into_any_element(),
                    match preview_err {
                        Some(e) => error_line(format!("Couldn't load the system prompt: {e}")).into_any_element(),
                        None => div()
                            .id("system-prompt")
                            .max_h(px(384.))
                            .overflow_y_scroll()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme::line())
                            .bg(theme::panel())
                            .px(px(10.))
                            .py(px(8.))
                            .text_px(12.5)
                            .text_color(if text.is_some() { theme::fg() } else { theme::faint() })
                            .child({
                                let shown: SharedString = text.unwrap_or_else(|| "Loading…".into()).into();
                                div()
                                    .child(shown.clone())
                                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Pre).name("System prompt").text(shown))
                            })
                            .into_any_element(),
                    },
                ],
            )
            .into_any_element(),
        ]
    }

    /// A prompt's text area: back to the default text is the default (null), so later changes to it apply.
    fn prompt_input(
        &mut self,
        field: &'static str,
        label: &'static str,
        text: &str,
        default: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        let key = format!("project-{field}");
        if let Some(e) = self.inputs.get(&key).cloned() {
            e.update(cx, |i, cx| i.follow(text, cx));
            return e;
        }
        let e = cx.new(|cx| {
            let mut style = InputStyle::textarea();
            style.min_lines = 4;
            style.max_height = Some(px(19.5 * 4. + 18.));
            TextArea::new(window, cx)
                .with_style(style)
                .with_aria_label(label)
                .with_text(text)
        });
        cx.observe(&e, |_, _, cx| cx.notify()).detach();
        let default = default.to_string();
        cx.subscribe(
            &e,
            move |p: &mut SettingsPage, input, ev: &InputEvent, cx| {
                if *ev == InputEvent::Changed {
                    let t = input.read(cx).text();
                    p.set_field(field, if t == default { Value::Null } else { t.into() }, cx);
                }
            },
        )
        .detach();
        self.inputs.insert(key, e.clone());
        e
    }

    fn project_review(
        &mut self,
        board: &Board,
        host: &str,
        form: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if form["use_workflows"].as_bool() == Some(true) {
            return vec![
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::alpha(theme::line(), 0.7))
                    .bg(theme::alpha(theme::raised(), 0.4))
                    .p(px(10.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text("This project uses workflows, so their steps review and summarise its tasks, not settings here."))
                    .into_any_element(),
            ];
        }
        let this = cx.entity().downgrade();
        let rounds = self.field_input(
            "review_rounds",
            &form["review_rounds"].as_i64().unwrap_or(0).to_string(),
            "",
            false,
            0,
            window,
            cx,
            |v| v.trim().parse::<i64>().unwrap_or(0).clamp(0, 20).into(),
        );
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *host && Some(p.id.as_str()) == form["profile_id"].as_str())
            .cloned();
        let configs: Vec<_> = board
            .claude_configs
            .iter()
            .filter(|c| *c.host_id == *host)
            .map(|c| (*c.item).clone())
            .collect();
        // `reviewerLabel`, and a summarizer's name, skills and prompt (`summarizerLabel`).
        let reviewer_label = |r: &huntaway_protocol::domain::Reviewer| {
            let config = match &r.claude_config_id {
                Some(id) => configs
                    .iter()
                    .find(|c| &c.id == id)
                    .map_or("Deleted config (uses the task's)".to_string(), |c| {
                        c.name.clone()
                    }),
                None => "The task's config".to_string(),
            };
            let mut parts = vec![
                config,
                r.model.clone().unwrap_or_else(|| "default model".into()),
                r.effort
                    .as_ref()
                    .map_or("default effort".into(), |e| format!("{e} effort")),
            ];
            if r.prompt.as_ref().is_some_and(|p| !p.trim().is_empty()) {
                parts.push("own instructions".into());
            }
            if let Some(n) = r.skills.as_ref().map(Vec::len).filter(|n| *n > 0) {
                parts.push(format!("{n} skill{}", if n == 1 { "" } else { "s" }));
            }
            parts.join(" · ")
        };
        let default = huntaway_protocol::domain::Reviewer {
            claude_config_id: None,
            model: None,
            effort: None,
            name: None,
            prompt: None,
            skills: None,
        };
        let inherit = |field: &'static str,
                       what: &'static str,
                       list: Vec<huntaway_protocol::domain::Reviewer>,
                       own_list: Option<AnyElement>| {
            let own = form[field].as_array().is_some_and(|a| !a.is_empty());
            let list = if list.is_empty() {
                vec![default.clone()]
            } else {
                list
            };
            let has = list
                .iter()
                .map(reviewer_label)
                .collect::<Vec<_>>()
                .join("; ");
            let this = this.clone();
            let value = serde_json::to_value(&list).unwrap_or_default();
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div().flex().child(
                        Select::new(
                            SharedString::from(format!("inherit-{field}")),
                            if own { "own" } else { "profile" },
                            vec![
                                SelectOption::new("profile", format!("The profile's {what}")),
                                SelectOption::new("own", format!("This project's own {what}")),
                            ],
                        )
                        .map(super::parts::small_select_style)
                        .on_change(move |v, _, cx| {
                            let next = if v.as_ref() == "own" {
                                value.clone()
                            } else {
                                json!([])
                            };
                            let _ = this.update(cx, |p, cx| p.set_field(field, next, cx));
                        }),
                    ),
                )
                .when(!own, |d| {
                    d.child(
                        div()
                            .text_px(12.5)
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(has)),
                    )
                })
                .when_some(own_list, |d, l| d.child(l))
        };
        let switch = |field: &'static str, label: &'static str, help: &'static str| {
            let this = this.clone();
            toggle_field(
                Toggle::new(
                    SharedString::from(format!("toggle-{field}")),
                    form[field].as_bool() == Some(true),
                    label,
                )
                .on_change(move |v, _, cx| {
                    let _ = this.update(cx, |p, cx| p.set_field(field, v.into(), cx));
                }),
                Help::new(SharedString::from(format!("help-{field}")), label)
                    .child(div().child(huntaway_a11y::text(help))),
            )
        };
        let reviewers = profile
            .as_ref()
            .map(|p| p.reviewers.clone())
            .unwrap_or_default();
        let summarizers = profile
            .as_ref()
            .map(|p| p.summarizers.clone())
            .unwrap_or_default();
        // The project's own lists, where it has them (task/Reviewers.tsx's `ReviewerList`, `SummarizerList`), with the
        // board's skills and the default instructions a reviewer's own can be given (`useReviewerExtras`).
        let project_id = form["id"].as_str().unwrap_or_default().to_string();
        let tools = self
            .query(
                host,
                "agentTools.project",
                json!({ "project_id": project_id }),
                QueryOptions::default(),
                cx,
            )
            .value
            .and_then(Result::ok);
        let defaults = self
            .query(
                host,
                "host.defaultPrompts",
                Value::Null,
                QueryOptions::default(),
                cx,
            )
            .value
            .and_then(Result::ok);
        let extras = match (&tools, &defaults) {
            (Some(t), Some(d)) => {
                let mut names: Vec<String> = t["skills"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(
                        t["global_skills"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|x| x["enabled"].as_bool() == Some(true)),
                    )
                    .filter_map(|x| x["name"].as_str().map(str::to_owned))
                    .collect();
                names.sort();
                names.dedup();
                let own_prompt = form["review_prompt"]
                    .as_str()
                    .filter(|p| !p.trim().is_empty());
                Some(super::reviewers::Extras {
                    skills: names,
                    inherited: own_prompt.map(str::to_owned).unwrap_or_else(|| {
                        d["review_prompt"].as_str().unwrap_or_default().to_owned()
                    }),
                })
            }
            _ => None,
        };
        let inherited_model = form["model"]
            .as_str()
            .filter(|m| !m.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| profile.as_ref().and_then(|p| p.default_model.clone()));
        let own_reviewers = form["reviewers"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            .then(|| {
                self.reviewer_list(
                    host,
                    &project_id,
                    super::reviewers::Kind::Reviewers,
                    form,
                    &configs,
                    inherited_model.clone(),
                    extras.clone(),
                    window,
                    cx,
                )
            });
        let own_summarizers = form["summarizers"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            .then(|| {
                self.reviewer_list(
                    host,
                    &project_id,
                    super::reviewers::Kind::Summarizers,
                    form,
                    &configs,
                    inherited_model.clone(),
                    extras.clone(),
                    window,
                    cx,
                )
            });
        vec![
            switch(
                "auto_review",
                "Review each task's changes when its agent finishes",
                "A reviewer agent checks the changes in its own thread while the task stays in In progress, and sends serious issues back to the task's agent to fix. Once the review passes, the task moves to In review.",
            )
            .into_any_element(),
            Field::new("Fix rounds")
                .help(Help::new("help-rounds", "Fix rounds").children(help_text(&[
                    "How many times in a row a review's serious issues go back to the agent to fix. After that, the task moves to Needs attention.",
                ])))
                .child(div().w(px(96.)).child(rounds))
                .into_any_element(),
            Field::new("Reviewers")
                .help(Help::new("help-reviewers", "Reviewers").children(help_text(&[
                    "Each reviews in a thread of its own, with its own agent, instructions and skills. Once they've all finished, their serious issues go to the task's agent together.",
                ])))
                .child(inherit("reviewers", "reviewers", reviewers, own_reviewers))
                .into_any_element(),
            group(
                "Summaries",
                None,
                vec![
                    switch(
                        "auto_summary",
                        "Summarise each task's changes once its review passes",
                        "An agent writes a summary of what changed in its own thread, which shows folded at the bottom of the task's thread. Summarise now, in that summary, writes one at any time.",
                    )
                    .into_any_element(),
                    Field::new("Summarizers")
                        .help(Help::new("help-summarizers", "Summarizers").children(help_text(&[
                            "The agents that write the summaries, each in a thread of its own. Give them different skills or prompts to compare them. A quick, cheap model is usually enough.",
                        ])))
                        .child(inherit("summarizers", "summarizers", summarizers, own_summarizers))
                        .into_any_element(),
                ],
            )
            .into_any_element(),
        ]
    }

    fn project_pull_requests(
        &mut self,
        board: &Board,
        form: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let this = cx.entity().downgrade();
        let preview = self.field_input(
            "pr_preview_url",
            form["pr_preview_url"].as_str().unwrap_or(""),
            "https://pr{pr}.example.com/",
            false,
            0,
            window,
            cx,
            Value::from,
        );
        let profile = board
            .profiles
            .iter()
            .find(|p| Some(p.id.as_str()) == form["profile_id"].as_str())
            .cloned();
        let set = |field: &'static str| {
            let this = this.clone();
            move |v: Value, cx: &mut gpui::App| {
                let _ = this.update(cx, |p, cx| p.set_field(field, v, cx));
            }
        };
        let switch = |field: &'static str, label: &'static str, help: &'static str| {
            let set = set(field);
            toggle_field(
                Toggle::new(
                    SharedString::from(format!("toggle-{field}")),
                    form[field].as_bool() == Some(true),
                    label,
                )
                .on_change(move |v, _, cx| set(v.into(), cx)),
                Help::new(SharedString::from(format!("help-{field}")), label)
                    .child(div().child(huntaway_a11y::text(help))),
            )
        };
        let tri = |field: &'static str,
                   id: &'static str,
                   profile_on: bool,
                   on: &'static str,
                   off: &'static str| {
            let set = set(field);
            let value = match form[field].as_bool() {
                None => "profile",
                Some(true) => "on",
                Some(false) => "off",
            };
            Select::new(
                id,
                value,
                vec![
                    SelectOption::new(
                        "profile",
                        format!(
                            "The profile's setting ({})",
                            if profile_on {
                                on.to_lowercase()
                            } else {
                                off.to_lowercase()
                            }
                        ),
                    ),
                    SelectOption::new("on", on),
                    SelectOption::new("off", off),
                ],
            )
            .map(super::parts::select_style)
            .on_change(move |v, _, cx| {
                set(
                    match v.as_ref() {
                        "on" => true.into(),
                        "off" => false.into(),
                        _ => Value::Null,
                    },
                    cx,
                )
            })
        };
        let set_watch = set("watch_pull_requests");
        vec![
            switch(
                "pull_requests",
                "Open a pull request for each task",
                "When the repository is on GitHub, a task's agent pushes its branch and opens a pull request before it finishes. Turned off, agents don't push or open one unless you ask, whatever the project's own instructions say.",
            )
            .into_any_element(),
            Field::new("Watch pull requests in review")
                .help(Help::new("help-watch", "Watch pull requests in review").children(help_text(&[
                    "While a task is in In review, the board reads its pull request every couple of minutes and sends its agent what's new, which starts its turn. Comments and reviews count only from people who can push to the repository, not from bots or the agents' own GitHub account.",
                ])))
                .child(
                    Select::new(
                        "watch-prs",
                        form["watch_pull_requests"].as_str().unwrap_or("off").to_string(),
                        vec![
                            SelectOption::new("off", "Off"),
                            SelectOption::new("failures", "Failed checks and conflicts wake the agent"),
                            SelectOption::new("all", "Failed checks, conflicts, comments and reviews wake the agent"),
                        ],
                    )
                    .map(super::parts::select_style)
                    .on_change(move |v, _, cx| set_watch(v.to_string().into(), cx)),
                )
                .into_any_element(),
            Field::new("Pull request previews")
                .help(Help::new("help-previews", "Pull request previews").child(help_code(&[
                    (false, "Where each task's pull request is previewed, with "),
                    (true, "{pr}"),
                    (false, " for its number. The task's card links to it while it's in In review. A preview URL set by hand stays."),
                ])))
                .child(preview)
                .into_any_element(),
            group(
                "Merging",
                None,
                vec![
                    Field::new("Require GitHub approval")
                        .help(Help::new("help-pr-approval", "Require GitHub approval").children(help_text(&[
                            "A task can only move to Ready for merge once its pull request has an approving review on GitHub, and none asking for changes. Tasks that get no pull request aren't held.",
                        ])))
                        .child(tri(
                            "require_pr_approval",
                            "pr-approval",
                            profile.as_ref().is_some_and(|p| p.require_pr_approval),
                            "Require an approving review",
                            "No review needed",
                        ))
                        .into_any_element(),
                    Field::new("Approve merges")
                        .help(Help::new("help-merge-approval", "Approve merges").children(help_text(&[
                            "When a task moves to Ready for merge, its agent first summarizes what will be merged, and merges only once you approve in its thread. Denied, the task goes back to In review.",
                        ])))
                        .child(tri(
                            "merge_approval",
                            "merge-approval",
                            profile.as_ref().is_some_and(|p| p.merge_approval),
                            "Approve each merge first",
                            "Merge without asking",
                        ))
                        .into_any_element(),
                    switch(
                        "done_when_merged",
                        "Move a task to Done when its pull request is merged on GitHub",
                        "Checked every few minutes for tasks in In review or Needs attention. A merged one's worktree is removed too, if nothing in it would be lost; one closed without merging moves its task to Needs attention.",
                    )
                    .into_any_element(),
                ],
            )
            .into_any_element(),
        ]
    }

    fn project_scripts(
        &mut self,
        form: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let any = self.field_input(
            "status_script",
            form["status_script"].as_str().unwrap_or(""),
            "notify-send \"$IA_TASK_KEY moved to $IA_NEW_STATUS\"",
            true,
            2,
            window,
            cx,
            Value::from,
        );
        let mut out = vec![
            Field::new("Any column")
                .help(
                    Help::new("help-any-column", "Any column").children(help_text(&[
                        "Runs on every move, before the column's own script.",
                    ])),
                )
                .child(under_textarea(any))
                .into_any_element(),
        ];
        for (id, label) in STATUSES {
            let key = format!("project-status-{id}");
            let value = form["status_scripts"][id]
                .as_str()
                .unwrap_or("")
                .to_string();
            let input = if let Some(e) = self.inputs.get(&key).cloned() {
                e.update(cx, |i, cx| i.follow(&value, cx));
                e
            } else {
                let e = cx.new(|cx| {
                    let mut style = InputStyle::textarea();
                    style.font_family = theme::MONO.into();
                    style.min_lines = 2;
                    style.max_height = Some(px(19.5 * 2. + 18.));
                    TextArea::new(window, cx)
                        .with_style(style)
                        .with_text(&value)
                        .with_placeholder(format!("Runs when a task moves to {label}"))
                });
                cx.observe(&e, |_, _, cx| cx.notify()).detach();
                cx.subscribe(
                    &e,
                    move |p: &mut SettingsPage, input, ev: &InputEvent, cx| {
                        if *ev == InputEvent::Changed {
                            let t = input.read(cx).text();
                            let board = p.client.board().get();
                            let pid = p.local.project.project_id.clone();
                            let mut columns = p
                                .local
                                .project
                                .edits
                                .get("status_scripts")
                                .cloned()
                                .or_else(|| {
                                    board
                                        .projects
                                        .iter()
                                        .chain(board.archived.iter())
                                        .find(|x| x.id == pid)
                                        .and_then(|x| serde_json::to_value(&x.status_scripts).ok())
                                })
                                .unwrap_or_else(|| json!({}));
                            columns[id] = t.into();
                            p.set_field("status_scripts", columns, cx);
                        }
                    },
                )
                .detach();
                self.inputs.insert(key, e.clone());
                e
            };
            out.push(
                Field::new(label)
                    .child(under_textarea(input))
                    .into_any_element(),
            );
        }
        // Each field 16 + 6 + 57 + 5.65px tall, 16px apart, from three quarters of a pixel down: placed where Chromium
        // snaps them.
        vec![
            super::parts::stack(0.75, 16., out.into_iter().map(|f| (84.65, f)).collect())
                .into_any_element(),
        ]
    }
}

/// A text area in a field: a textarea is inline-block, and the line it's on in a block box puts the strut's descent
/// (5.65px of the body's 14px text on 1.5) under it.
fn under_textarea(input: Entity<TextInput>) -> gpui::Div {
    div().pb(px(5.65)).child(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_sends_blanks_as_none_and_the_move_when_asked() {
        let mut edits = Map::new();
        edits.insert("model".into(), "".into());
        edits.insert("group_name".into(), "  Web ".into());
        edits.insert("claude_config_ids".into(), json!([]));
        edits.insert("repo_path".into(), "/new".into());
        let patch = patch_of(&edits, true, true);
        assert_eq!(patch["model"], Value::Null);
        assert_eq!(patch["group_name"], "Web");
        assert_eq!(patch["claude_config_ids"], Value::Null);
        assert_eq!(patch["move_repo"], true);
        assert!(!patch_of(&edits, true, false).contains_key("move_repo"));
        assert!(same_value(&json!(""), &Value::Null));
        assert!(!same_value(&json!("a"), &Value::Null));
    }
}

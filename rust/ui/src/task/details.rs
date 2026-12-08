//! The Details tab and the column beside the task's other tabs (view/details/): Details.tsx's `DetailsTab` (the title
//! and description, with the room of the main area) and `DetailsSide` (the status and everything else set by hand),
//! one list where there's no room for two columns; and KeyItems.tsx, what the column shows beside the other tabs.
//!
//! Its sections of more than a field are in files of their own: the status (status.rs), what it merges into and the
//! stack's levels (merges.rs, levels.rs), other tasks (lists.rs), its failed checks (checks.rs), the plugins' panels
//! (panels.rs), the worktree (worktree.rs) and the agent (agent.rs); the column beside the other tabs is key_items.rs.

use gpui::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::board::{Board, HostItem};
use huntaway_editor::TextInput;
use huntaway_markdown::Markdown;
use huntaway_protocol::domain::{Status, Task, TaskKind, TodoStatus};
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::TaskView;
use super::fields::{Part, SavedField};
use super::model::{self, Mode, facts};
use super::section::{error, faint, note, row, section};
use crate::board::dialogs::Leave;
use crate::board::move_ask::Asking;
use crate::board::reads::PreviewDot;

/// The key the collapsed sections are kept under in this browser (Section.tsx's `COLLAPSED_KEY`).
pub(super) const COLLAPSED_KEY: &str = "ia.details.collapsed";

/// What the details keep between frames.
pub struct DetailsState {
    /// The task marked seen in In review (once per task).
    pub marked_seen: Option<String>,
    /// The Title section's field while it's edited, and why its save failed.
    pub(super) title: Option<Entity<TextInput>>,
    pub(super) title_err: Option<String>,
    /// The description's field while it's edited, with the description as it was when editing started.
    pub(super) desc: Option<(Entity<TextInput>, String)>,
    pub(super) desc_err: Option<String>,
    /// The description drawn, for the text it was made from.
    pub(super) desc_md: Option<(String, Entity<Markdown>)>,
    preview: SavedField,
    pr: SavedField,
    start: SavedField,
    /// What went wrong with each part, until it's tried again.
    pub(super) errs: std::collections::HashMap<&'static str, String>,
    pub(super) confirm: Option<Entity<ConfirmModal>>,
    /// A move that asks first (status.rs): the task, where to, whether its unfinished todo list was let go, and what's
    /// asked.
    pub(super) asking: Option<(HostItem<Task>, Status, bool, Asking)>,
    /// Move to project…'s dialog (board/dialogs.rs).
    dialog: Option<gpui::AnyView>,
    /// The Agent section is open (collapsible, closed at first).
    pub(super) agent_open: Option<bool>,
    pub(super) worktree_busy: bool,
    pub(super) fix_busy: bool,
    /// The head commit whose failed checks were sent, while it's still the one that failed.
    pub(super) sent_head: Option<String>,
}

impl DetailsState {
    pub fn new(window: &mut Window, cx: &mut Context<TaskView>) -> Self {
        Self {
            marked_seen: None,
            title: None,
            title_err: None,
            desc: None,
            desc_err: None,
            desc_md: None,
            preview: SavedField::new(
                Part::Preview,
                "https://… (where to try this task)",
                window,
                cx,
            ),
            pr: SavedField::new(
                Part::Pr,
                "https://… (found with gh once the agent opens one)",
                window,
                cx,
            ),
            start: SavedField::new(Part::Start, "", window, cx),
            errs: Default::default(),
            confirm: None,
            asking: None,
            dialog: None,
            agent_open: None,
            worktree_busy: false,
            fix_busy: false,
            sent_head: None,
        }
    }

    pub(super) fn field_mut(&mut self, part: Part) -> &mut SavedField {
        match part {
            Part::Preview => &mut self.preview,
            Part::Pr => &mut self.pr,
            Part::Start => &mut self.start,
        }
    }

    /// The dialogs open over the view.
    pub fn modals(&self) -> Option<AnyElement> {
        self.confirm
            .clone()
            .map(|m| m.into_any_element())
            .or_else(|| self.dialog.clone().map(|d| d.into_any_element()))
    }
}

pub(super) fn red_box(text: impl Into<SharedString>) -> impl IntoElement {
    error(text).mt(px(8.))
}

impl TaskView {
    /// Changes the task, and says why it couldn't under `part`.
    pub(super) fn change(
        &mut self,
        task: &HostItem<Task>,
        part: &'static str,
        patch: serde_json::Value,
        clear: bool,
        cx: &mut Context<Self>,
    ) {
        if clear {
            self.details.errs.remove(part);
        }
        self.update_task(task, patch, cx, move |view, r, _| {
            if let Err(Some(why)) = r {
                view.details.errs.insert(part, why);
            }
        });
    }

    pub(super) fn part_error(&self, part: &str) -> Option<impl IntoElement + use<>> {
        self.details.errs.get(part).cloned().map(red_box)
    }

    /// The Details tab (`DetailsTab`): with `columns` the title and the description have it to themselves, the rest
    /// beside it; without, it's one list, the status first.
    pub(crate) fn details_tab(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        columns: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fx = facts(task);
        let mut list = div().flex().flex_col();
        if !columns && !fx.lasting {
            list = list.child(self.status_section(task, window, cx));
        }
        let mut main = div().flex().flex_col().child(self.title_section(task, cx));
        if !fx.assistant {
            main = main.child(self.description_section(task, columns, window, cx));
        }
        if columns {
            list = list.child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(768.))
                    .py(px(4.))
                    .child(main),
            );
        } else {
            list = list.child(main);
            list = list.children(self.details_rest(task, board, window, cx));
        }
        super::section::scroll_column("details", window, cx, list)
            .size_full()
            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).attr("data-details", ""))
            .into_any_element()
    }

    /// Beside the Details tab where there's room (`DetailsSide`): the status, and everything else set by hand.
    pub(crate) fn details_side(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fx = facts(task);
        div()
            .flex()
            .flex_col()
            .when(!fx.lasting, |d| {
                d.child(self.status_section(task, window, cx))
            })
            .children(self.details_rest(task, board, window, cx))
            .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Complementary))
            .into_any_element()
    }

    /// Everything after the task's status, title and description (`DetailsRest`).
    fn details_rest(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let fx = facts(task);
        let project = model::project_of(board, &task.host_id, task);
        let profile = board
            .profiles
            .iter()
            .find(|p| *p.host_id == *task.host_id && p.id == task.profile_id);
        let asana = profile.is_none_or(|p| p.asana_enabled);
        let this = cx.entity();
        let mut out: Vec<AnyElement> = vec![];
        // G3.7: the assistant's tracked work.
        if fx.assistant {
            out.push(crate::assistant::tracked::section_of(
                task,
                board,
                &self.client,
                self.store.as_ref(),
                self.router.as_ref(),
                window,
                cx,
            ));
        }
        out.extend(todos_section(task));
        if task.kind == TaskKind::Task
            && ((asana && !fx.lasting) || !task.external_links.is_empty())
        {
            out.push(self.asana_section(task, asana, cx));
        }
        out.extend(self.fanout_section(task, board));
        // HE-120: the set of tasks across repositories it's in (sets.rs).
        out.extend(crate::sets::set_section(task, board, self.router.as_ref()));
        if fx.group_task
            || model::task_labels(task).contains(&huntaway_protocol::domain::DocumentLabel::Plan)
        {
            out.push(self.created_tasks_section(task, board));
        }
        if task.kind == TaskKind::Task && !fx.assistant {
            out.push(self.labels_section(task, cx));
        }
        if fx.scratch {
            let text = if task.project_id.is_some() {
                "Its agent works in the task's own folder, with no worktree, and reads the repository.".to_string()
            } else {
                format!(
                    "In no project: its agent works in {}, with no repository.",
                    if task.work_dir.is_some() {
                        "this folder"
                    } else {
                        "the task's own folder"
                    }
                )
            };
            let body = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(note(text))
                .children(task.work_dir.clone().map(|w| {
                    row(
                        "Folder",
                        div()
                            .mono()
                            .text_px(11.)
                            .child(huntaway_widgets::break_all::break_all(w, 0.)),
                    )
                }));
            out.push(section("Scratch", None, Some(body.into_any_element())).into_any_element());
        }
        if let Some((title, text)) = lasting_text(task, board) {
            out.push(section(title, None, Some(note(text).into_any_element())).into_any_element());
        }
        // G3.7: the assistant's approval rules (`RulesSection`, collapsible).
        if fx.assistant {
            out.push(crate::assistant::rules::section_of(
                task,
                &self.client,
                self.store.as_ref(),
                window,
                cx,
            ));
        }
        if task.kind == TaskKind::Task && !fx.group_task && !fx.scratch && !fx.lasting {
            out.push(
                section(
                    "Depends on",
                    None,
                    Some(self.dependencies(task, board, false, cx)),
                )
                .into_any_element(),
            );
        }
        if !fx.lasting {
            self.details.preview.follow(
                &task.id,
                task.preview_url.as_deref().unwrap_or(""),
                window,
                cx,
            );
            // `showsPreview`: in review, with a preview.
            let right = task
                .preview_url
                .clone()
                .filter(|_| task.status == Status::InReview)
                .map(|u| {
                    div()
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .child(PreviewDot {
                            url: u,
                            host: task.host_id.to_string(),
                            label: true,
                            client: Some(self.client.clone()),
                        })
                        .into_any_element()
                });
            let body = div()
                .child(self.details.preview.input.clone())
                .children(self.part_error("preview"));
            out.push(section("Preview", right, Some(body.into_any_element())).into_any_element());
        }
        // G5.3: the project's workflows, and how each last ran on the task.
        if let Some(list) = crate::workflows::run::workflows_list(&self.client, task, window, cx) {
            out.push(section("Workflows", None, Some(list)).into_any_element());
        }
        // HE-34: the plugins' panels for it.
        out.extend(self.plugin_sections(task, window, cx));
        // HE-148: the generated images attached to it.
        out.extend(crate::images::section(
            &self.client,
            self.router.as_ref(),
            task,
            board,
            window,
            cx,
        ));
        if task.kind == TaskKind::Task && fx.code {
            self.details
                .pr
                .follow(&task.id, task.pr_url.as_deref().unwrap_or(""), window, cx);
            let right = task.pr_url.clone().map(|u| {
                div()
                    .text_px(11.5)
                    .text_color(theme::faint())
                    .child(huntaway_widgets::links::pr_icon(u, true, theme::faint()))
                    .into_any_element()
            });
            let body = div()
                .child(self.details.pr.input.clone())
                .children(self.part_error("pr"))
                .children(self.failed_checks(task, cx));
            out.push(
                section("Pull request", right, Some(body.into_any_element())).into_any_element(),
            );
        }
        out.extend(self.merges_sections(task, board, false, cx));
        if fx.code {
            out.push(self.worktree_section(task, project.map(|p| &*p.item), board, window, cx));
        }
        out.push(self.agent_section(task, board, cx));
        if !fx.assistant {
            let del = this.clone();
            let mv = this.clone();
            let t = task.clone();
            out.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(16.))
                    .when(task.kind == TaskKind::Task && !fx.lasting, |d| {
                        d.child(
                            Button::new("move")
                                .small()
                                .icon(Icon::ArrowRightLeft, 12.)
                                .label("Move to project…")
                                .on_click({
                                    let t = task.clone();
                                    move |_, _, cx| {
                                        let t = t.clone();
                                        mv.update(cx, |v, cx| v.open_move(t, cx))
                                    }
                                }),
                        )
                    })
                    .child(
                        Button::new("delete")
                            .small()
                            .danger()
                            .icon(Icon::Trash2, 12.)
                            .label("Delete task")
                            .on_click(move |_, _, cx| del.update(cx, |v, cx| v.ask_delete(&t, cx))),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// Delete task: asked, then deleted, leaving what showed it.
    fn ask_delete(&mut self, task: &HostItem<Task>, cx: &mut Context<Self>) {
        let view = cx.entity();
        let leave = match self.mode {
            Mode::Modal => Leave::Modal,
            Mode::Page => Leave::Page,
            Mode::Panel | Mode::Expanded => Leave::Panel,
        };
        let modal = crate::board::dialogs::delete_dialog(
            task,
            Some(self.client.clone()),
            self.router.clone(),
            leave,
            move |_, cx| {
                view.update(cx, |v, cx| {
                    v.details.confirm = None;
                    cx.notify();
                })
            },
            cx,
        );
        self.details.confirm = Some(modal);
        cx.notify();
    }

    /// Move to project…: the dialog that makes the task in another project (board/dialogs.rs).
    fn open_move(&mut self, task: HostItem<Task>, cx: &mut Context<Self>) {
        let view = cx.entity();
        let d = cx.new(|_| {
            crate::board::dialogs::MoveTaskDialog::new(
                task,
                self.client.clone(),
                self.router.clone(),
                move |_, cx| {
                    view.update(cx, |v, cx| {
                        v.details.dialog = None;
                        cx.notify();
                    })
                },
            )
        });
        self.details.dialog = Some(d.into());
        cx.notify();
    }

    /// The task's Asana links (`LinkedTasks`), each removable, and the button that links another.
    fn asana_section(
        &mut self,
        task: &HostItem<Task>,
        can_link: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let links = task.external_links.clone();
        let mut body = div().flex().flex_col().gap(px(8.));
        if links.is_empty() {
            body = body.child(faint("Not linked to an Asana task."));
        } else {
            let (this, t, all) = (this.clone(), task.clone(), links.clone());
            body = body.child(crate::asana::link_list(
                &links,
                false,
                std::rc::Rc::new(move |i, _, cx| {
                    let rest: Vec<_> = all
                        .iter()
                        .enumerate()
                        .filter(|(j, _)| *j != i)
                        .map(|(_, l)| l.clone())
                        .collect();
                    this.update(cx, |v, cx| {
                        v.change(&t, "asana", json!({ "external_links": rest }), true, cx)
                    })
                }),
            ));
        }
        if can_link {
            let this = this.clone();
            let t = task.clone();
            let client = self.client.clone();
            body = body.child(
                div().flex().child(
                    Button::new("link-asana")
                        .small()
                        .icon(Icon::Link2, 12.)
                        .label("Link Asana task…")
                        .on_click(move |_, window, cx| {
                            let (this, t2) = (this.clone(), t.clone());
                            crate::asana::open_picker(
                                &client,
                                &t.host_id,
                                &t.profile_id,
                                t.external_links.clone(),
                                move |picked, _, cx| {
                                    let mut next = t2.external_links.clone();
                                    next.push(crate::asana::asana_link(&picked));
                                    this.update(cx, |v, cx| {
                                        v.change(
                                            &t2,
                                            "asana",
                                            json!({ "external_links": next }),
                                            true,
                                            cx,
                                        )
                                    })
                                },
                                |_, _| {},
                                window,
                                cx,
                            );
                        }),
                ),
            );
        }
        let body = body.children(self.details.errs.get("asana").cloned().map(error));
        section("Asana", None, Some(body.into_any_element())).into_any_element()
    }

    /// The task's labels, to add and take off (`LabelsSection`).
    fn labels_section(&mut self, task: &HostItem<Task>, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let labels = model::task_labels(task);
        let mut chips = div().flex().flex_wrap().gap(px(4.));
        for l in model::LABELS {
            let on = labels.contains(&l);
            let (name, hint) = model::label_info(l);
            let this = this.clone();
            let t = task.clone();
            let next: Vec<&str> = if on {
                labels
                    .iter()
                    .filter(|x| **x != l)
                    .map(|x| model::label_id(*x))
                    .collect()
            } else {
                model::LABELS
                    .iter()
                    .filter(|x| **x == l || labels.contains(x))
                    .map(|x| model::label_id(*x))
                    .collect()
            };
            let color: gpui::Hsla = if on {
                theme::accent().into()
            } else {
                theme::muted().into()
            };
            let label_icon = match l {
                huntaway_protocol::domain::DocumentLabel::Plan => Icon::ClipboardList,
                huntaway_protocol::domain::DocumentLabel::Artifact => Icon::Sparkles,
                huntaway_protocol::domain::DocumentLabel::Diagram => Icon::Workflow,
            };
            chips = chips.child(
                div()
                    .id(SharedString::from(format!("label-{name}")))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(24.))
                    .rounded(px(6.))
                    .border_1()
                    .px(px(8.))
                    .text_px(12.)
                    .text_color(color)
                    .when(on, |d| {
                        d.border_color(alpha(theme::accent(), 0.5))
                            .bg(alpha(theme::accent(), 0.1))
                    })
                    .when(!on, |d| {
                        d.border_color(theme::line())
                            .hover(|s| s.border_color(theme::line_strong()).text_color(theme::fg()))
                    })
                    .tooltip(huntaway_widgets::tooltip::text(format!(
                        "{} the {} label: {hint}",
                        if on { "Take off" } else { "Add" },
                        name.to_lowercase()
                    )))
                    .child(icon(label_icon, 12., color))
                    .child(huntaway_a11y::text(name))
                    .on_click(move |_, _, cx| {
                        let next = next.clone();
                        this.update(cx, |v, cx| {
                            v.details.errs.remove("labels");
                            v.update_task(&t, json!({ "labels": next }), cx, |v, r, _| {
                                if let Err(Some(why)) = r {
                                    v.details.errs.insert(
                                        "labels",
                                        format!("Couldn't change the labels: {why}"),
                                    );
                                }
                            })
                        })
                    }),
            );
        }
        let fx = facts(task);
        let where_ = if fx.group_task {
            "group's repositories"
        } else {
            "project's repository"
        };
        let mut text = if fx.docs_only {
            format!(
                "Rather than changing code, its agent makes {}, reading the {where_}, and publishes it with docs.",
                if labels.is_empty() {
                    "a document for each label it's given"
                } else {
                    "a document for each label"
                }
            )
        } else if !labels.is_empty() {
            "Besides its other work, its agent makes a document for each label, publishes it with docs and links it in the thread.".into()
        } else {
            "A label has its agent make a document besides its other work: a plan to agree on first, an artifact or a diagram, published with docs and linked in the thread.".into()
        };
        if task.running {
            text += " A label changed while its agent works reaches it the next time it starts.";
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(chips)
            .child(note(text))
            .children(self.details.errs.get("labels").cloned().map(error));
        section("Labels", None, Some(body.into_any_element())).into_any_element()
    }
}

/// What the section of a thread that lasts says of it, with its title; none for a task.
fn lasting_text(task: &HostItem<Task>, board: &Board) -> Option<(&'static str, String)> {
    let fx = facts(task);
    if fx.pens_thread {
        return Some(("Pens thread", "This profile's pens thread: one lasting conversation that arranges the pens, the tabs over the profile's board. Tell it what you're working on and it sets them up; it doesn't change the tasks themselves unless you ask.".into()));
    }
    if fx.pen_thread {
        let pen = board
            .pens
            .iter()
            .find(|p| p.host_id == task.host_id && p.thread_id.as_deref() == Some(&task.id));
        let whose = pen.map_or("The thread of a pen that's gone".into(), |p| {
            format!("The {} pen's own thread", p.name)
        });
        return Some((
            "Pen thread",
            format!(
                "{whose}: one lasting conversation about the pen's tasks. Its agent is told which tasks are in the pen, puts the tasks it creates there, and keeps notes on what the pen is for. It's renamed with the pen, and deleted with it."
            ),
        ));
    }
    if fx.stack_thread {
        let bottom = task.parent_id.as_ref().and_then(|id| board.tasks.get(id));
        let whose = bottom.map_or("The thread of a stack that's gone".into(), |t| {
            format!("The own thread of the stack that starts with {}", t.title)
        });
        return Some((
            "Stack thread",
            format!(
                "{whose}: one lasting conversation that manages the stack as a whole. Message it to restack the levels onto each other, push them or set their pull requests right; the levels' agents hand it that work too. Its agent is told the levels, their branches and worktrees each time it starts."
            ),
        ));
    }
    if fx.learning_thread {
        let (reads, page) = if task.project_id.is_some() {
            (
                "It reads the project's repository without changing it",
                "project",
            )
        } else {
            (
                "Its subject isn't a part of a project, so it teaches from sources it finds and reads",
                "profile",
            )
        };
        return Some((
            "Learning thread",
            format!(
                "A learning subject's thread: one lasting conversation in which its agent teaches you the subject and questions you on it. {reads}, and the board keeps the record of what you were asked outside the conversation, so /new loses nothing. It's on the {page}'s Learn page, and removing the subject deletes it."
            ),
        ));
    }
    None
}

/// The agent's todo list in full, with how far through it is (`TodosSection`); nothing without one.
pub(crate) fn todos_section(task: &Task) -> Option<AnyElement> {
    if task.todos.is_empty() {
        return None;
    }
    let done = task
        .todos
        .iter()
        .filter(|t| t.status == TodoStatus::Completed)
        .count();
    let mut list = div()
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::List).name("Todo list"),
        ))
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_px(12.5)
        .line_height(px(17.1875));
    for t in &task.todos {
        let (mark, color): (&str, gpui::Hsla) = match t.status {
            TodoStatus::Completed => ("✓", theme::faint().into()),
            TodoStatus::InProgress => ("◐", theme::fg().into()),
            TodoStatus::Pending => ("○", theme::muted().into()),
        };
        list = list.child(
            div()
                .child(huntaway_a11y::open(huntaway_a11y::Node::new(
                    huntaway_a11y::Role::ListItem,
                )))
                .flex()
                .gap(px(6.))
                .text_color(color)
                .child(div().flex_none().child(huntaway_a11y::text(mark)))
                .child(
                    div()
                        .min_w_0()
                        .when(t.status == TodoStatus::Completed, |d| d.line_through())
                        .child(huntaway_a11y::text(t.text.clone())),
                ),
        );
    }
    let right = div()
        .text_px(11.5)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(format!("{done}/{}", task.todos.len())))
        .into_any_element();
    Some(section("Todo list", Some(right), Some(list.into_any_element())).into_any_element())
}

impl TaskView {
    /// Whether a field of its details holds something unsaved (React's `data-draft`): the title or the description
    /// being edited, changed.
    pub(crate) fn has_draft(&self, cx: &App) -> bool {
        let task = self.client.board().with(|b| {
            model::find_task(b, &self.task_id).map(|t| (t.title.clone(), t.description.clone()))
        });
        let Some((title, description)) = task else {
            return false;
        };
        self.details
            .title
            .as_ref()
            .is_some_and(|i| i.read(cx).text() != title)
            || self
                .details
                .desc
                .as_ref()
                .is_some_and(|(i, _)| i.read(cx).text() != description)
    }
}

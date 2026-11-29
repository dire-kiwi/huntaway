//! The Details tab and the column beside the task's other tabs (view/details/): Details.tsx's `DetailsTab` (the title
//! and description, with the room of the main area) and `DetailsSide` (the status and everything else set by hand),
//! one list where there's no room for two columns; and KeyItems.tsx, what the column shows beside the other tabs.
//!
//! Not drawn yet, each another task's component: the sections of stacks, sets, fanouts, merges and the tasks a plan
//! created (G2.3), tracked work, rules and workflows (G3.7), the plugins' panels (G5.5), the subagents (G3.2), the move
//! dialog (G2.1) and the Asana picker's search (`profiles.asanaTasks`; its button says so).

use gpui::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement,
    SharedString, Styled, Window, div, prelude::*, px,
};
use huntaway_client::board::{Board, HostItem};
use huntaway_editor::{EnterKey, InputEvent, InputStyle, Keys, TextArea, TextInput};
use huntaway_markdown::{Markdown, Options};
use huntaway_protocol::domain::{Resolution, Status, Task, TaskKind, TodoStatus, WorktreeState};
use huntaway_widgets::controls::{Button, Toggle};
use huntaway_widgets::modal::ConfirmModal;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::status::status_icon;
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use huntaway_a11y::A11yExt as _;

use super::model::{self, facts};
use super::section::{error, faint, note, row, section};
use super::{SavedField, TaskView};

/// The key the collapsed sections are kept under in this browser (Section.tsx's `COLLAPSED_KEY`).
const COLLAPSED_KEY: &str = "ia.details.collapsed";

/// What the details keep between frames.
pub struct DetailsState {
    /// The task marked seen in In review (once per task).
    pub marked_seen: Option<String>,
    /// The Title section's field while it's edited, and why its save failed.
    title: Option<Entity<TextInput>>,
    title_err: Option<String>,
    /// The description's field while it's edited, with the description as it was when editing started.
    desc: Option<(Entity<TextInput>, String)>,
    desc_err: Option<String>,
    /// The description drawn, for the text it was made from.
    desc_md: Option<(String, Entity<Markdown>)>,
    preview: SavedField,
    pr: SavedField,
    /// What went wrong with each part, until it's tried again.
    errs: std::collections::HashMap<&'static str, String>,
    confirm: Option<Entity<ConfirmModal>>,
    /// Move to project…'s dialog (board/dialogs.rs).
    dialog: Option<gpui::AnyView>,
    /// The Agent section is open (collapsible, closed at first).
    agent_open: Option<bool>,
    worktree_busy: bool,
    fix_busy: bool,
    /// The head commit whose failed checks were sent, while it's still the one that failed.
    sent_head: Option<String>,
    delete_branch: bool,
}

fn saved_field(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<TaskView>,
) -> SavedField {
    let input = cx.new(|cx| {
        TextInput::new(window, cx)
            .with_placeholder(placeholder)
            // `h-7 text-[12px]` after the Input's own `h-8 text-[13px]`: the stylesheet's order keeps h-8 and 13px.
            .with_style(InputStyle::field())
    });
    SavedField { input, base: None }
}

impl DetailsState {
    pub fn new(window: &mut Window, cx: &mut Context<TaskView>) -> Self {
        let preview = saved_field("https://… (where to try this task)", window, cx);
        let pr = saved_field(
            "https://… (found with gh once the agent opens one)",
            window,
            cx,
        );
        for (input, part) in [(preview.input.clone(), "preview"), (pr.input.clone(), "pr")] {
            cx.subscribe_in(
                &input,
                window,
                move |view, input, e: &InputEvent, window, cx| match e {
                    InputEvent::Focused => {
                        let text = input.read(cx).text();
                        view.details.field_mut(part).base = Some(text);
                    }
                    InputEvent::Submit(_) => window.blur(cx),
                    InputEvent::Blurred => {
                        view.save_field(part, cx);
                        // Left, it follows the task again (`useDraft`).
                        cx.notify();
                    }
                    _ => {}
                },
            )
            .detach();
        }
        Self {
            marked_seen: None,
            title: None,
            title_err: None,
            desc: None,
            desc_err: None,
            desc_md: None,
            preview,
            pr,
            errs: Default::default(),
            confirm: None,
            dialog: None,
            agent_open: None,
            worktree_busy: false,
            fix_busy: false,
            sent_head: None,
            delete_branch: false,
        }
    }

    fn field_mut(&mut self, part: &str) -> &mut SavedField {
        if part == "pr" {
            &mut self.pr
        } else {
            &mut self.preview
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

/// A field's text follows the task's value while it's neither focused nor changed (`useDraft`).
fn follow_field(field: &SavedField, value: &str, window: &Window, cx: &mut App) {
    if field.base.is_some() || field.input.read(cx).is_focused(window) {
        return;
    }
    if field.input.read(cx).text() != value {
        field.input.update(cx, |i, cx| i.set_text(value, cx));
    }
}

fn red_box(text: impl Into<SharedString>) -> impl IntoElement {
    error(text).mt(px(8.))
}

impl TaskView {
    /// A field left: saved, trimmed, if it changed since it was focused.
    fn save_field(&mut self, part: &'static str, cx: &mut Context<Self>) {
        let field = self.details.field_mut(part);
        let Some(base) = field.base.take() else {
            return;
        };
        let input = field.input.clone();
        let text = input.read(cx).text();
        if text == base {
            return;
        }
        let v = text.trim().to_owned();
        input.update(cx, |i, cx| i.set_text(&v, cx));
        let board = self.client.board().get();
        let Some(task) = self.task(&board) else {
            return;
        };
        let key = if part == "pr" {
            "pr_url"
        } else {
            "preview_url"
        };
        let value = if v.is_empty() { json!(null) } else { json!(v) };
        self.details.errs.remove(part);
        self.update_task(&task, json!({ key: value }), cx, move |view, r, _| {
            if let Err(Some(why)) = r {
                view.details.errs.insert(part, why);
            }
        });
    }

    fn change(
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

    fn part_error(&self, part: &str) -> Option<impl IntoElement + use<>> {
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
            .into_any_element()
    }

    fn title_section(&mut self, task: &HostItem<Task>, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        let editing = self.details.title.clone();
        let right = editing.is_none().then(|| {
            let this = this.clone();
            let title = task.title.clone();
            super::section::named_title_button("Edit", Some("Edit title"))
                .id("edit-title")
                .on_click(move |_, window, cx| {
                    let title = title.clone();
                    this.update(cx, |v, cx| v.edit_title_section(&title, window, cx))
                })
                .into_any_element()
        });
        let body: AnyElement = match editing {
            Some(input) => {
                let cancel = this.clone();
                let save = this.clone();
                let empty = input.read(cx).text().trim().is_empty();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(input)
                    .children(self.details.title_err.clone().map(error))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::new("cancel-title")
                                    .small()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(move |_, _, cx| {
                                        cancel.update(cx, |v, cx| {
                                            v.details.title = None;
                                            v.details.title_err = None;
                                            cx.notify();
                                        })
                                    }),
                            )
                            .child(
                                Button::new("save-title")
                                    .small()
                                    .primary()
                                    .disabled(empty)
                                    .label("Save")
                                    .on_click(move |_, _, cx| {
                                        save.update(cx, |v, cx| v.save_title_section(cx))
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            None => {
                let unpin = task.title_pinned.then(|| {
                    let this = this.clone();
                    let t = task.clone();
                    div()
                        .mt(px(6.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_px(11.5)
                        .line_height(px(17.25))
                        .text_color(theme::faint())
                        .child(icon(Icon::Pin, 11., theme::faint()))
                        .child(div().min_w_0().flex_1().child(huntaway_a11y::text(
                            "Set by hand, so it doesn't follow your messages.",
                        )))
                        .child(
                            div()
                                .id("unpin-title")
                                .flex_none()
                                .hover(|s| s.text_color(theme::fg()))
                                .child(huntaway_a11y::text("Unpin"))
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |v, cx| {
                                        v.details.title_err = None;
                                        v.update_task(
                                            &t,
                                            json!({ "title_pinned": false }),
                                            cx,
                                            |v, r, _| {
                                                if let Err(Some(why)) = r {
                                                    v.details.title_err = Some(format!(
                                                        "Couldn't unpin the title: {why}"
                                                    ));
                                                }
                                            },
                                        )
                                    })
                                }),
                        )
                });
                div()
                    .child(
                        div()
                            .text_px(13.)
                            .line_height(px(19.5))
                            // A line's 19.5px, which GPUI's text would round to 19: 20 ends the section on Chromium's pixel.
                            .min_h(px(20.))
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(SharedString::from(task.title.clone()))),
                    )
                    .children(unpin)
                    .children(self.details.title_err.clone().map(red_box))
                    .into_any_element()
            }
        };
        section("Title", right, Some(body)).into_any_element()
    }

    fn edit_title_section(&mut self, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_text(title)
                .with_name("Title")
                .with_keys(Keys {
                    escape: EnterKey::Emit,
                    ..Keys::field()
                })
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&input, window, |view, _, e: &InputEvent, _, cx| match e {
            InputEvent::Submit(_) => view.save_title_section(cx),
            InputEvent::Escape => {
                view.details.title = None;
                cx.notify();
            }
            InputEvent::Changed => cx.notify(),
            _ => {}
        })
        .detach();
        self.details.title = Some(input);
        self.details.title_err = None;
        cx.notify();
    }

    /// TitleSection's `save`: unchanged closes it; a failure stays, saying why.
    fn save_title_section(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.details.title.clone() else {
            return;
        };
        let typed = input.read(cx).text().trim().to_owned();
        if typed.is_empty() {
            return;
        }
        let board = self.client.board().get();
        let Some(task) = self.task(&board) else {
            return;
        };
        if typed == task.title {
            self.details.title = None;
            cx.notify();
            return;
        }
        self.details.title_err = None;
        self.update_task(&task, json!({ "title": typed }), cx, |v, r, _| match r {
            Ok(_) => v.details.title = None,
            Err(Some(why)) => {
                v.details.title_err = Some(format!("Couldn't rename the task: {why}"))
            }
            Err(None) => {}
        });
    }

    fn description_section(
        &mut self,
        task: &HostItem<Task>,
        large: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let editing = self.details.desc.clone();
        let right = editing.is_none().then(|| {
            let this = this.clone();
            let desc = task.description.clone();
            super::section::named_title_button("Edit", Some("Edit description"))
                .id("edit-description")
                .on_click(move |_, window, cx| {
                    let desc = desc.clone();
                    this.update(cx, |v, cx| v.edit_description(&desc, large, window, cx))
                })
                .into_any_element()
        });
        let body: AnyElement = match editing {
            Some((input, base)) => {
                let cancel = this.clone();
                let save = this.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(input)
                    .when(task.description != base, |d| {
                        d.child(
                            div()
                                .text_px(11.5)
                                .text_color(alpha(tw::amber_200(), 0.9))
                                .child(huntaway_a11y::text("It was changed while you were editing it: saving replaces that change.")),
                        )
                    })
                    .children(self.details.desc_err.clone().map(error))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::new("cancel-description")
                                    .small()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(move |_, _, cx| {
                                        cancel.update(cx, |v, cx| {
                                            v.details.desc = None;
                                            v.details.desc_err = None;
                                            cx.notify();
                                        })
                                    }),
                            )
                            .child(
                                Button::new("save-description")
                                    .small()
                                    .primary()
                                    // "Save", then the keys (`touch:hidden`: not on a phone).
                                    .child(sized_text(window, "Save", theme::SANS, 12., FontWeight::NORMAL))
                                    .when(!huntaway_widgets::touch(), |b| {
                                        b.child(
                                            sized_text(
                                                window,
                                                huntaway_widgets::controls::submit_keys(),
                                                theme::SANS,
                                                12.,
                                                FontWeight::NORMAL,
                                            )
                                            .text_color(white(0.6)),
                                        )
                                    })
                                    .on_click(move |_, _, cx| {
                                        save.update(cx, |v, cx| v.save_description(cx))
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            None if task.description.trim().is_empty() => {
                faint("No description.").into_any_element()
            }
            None => {
                let text = task.description.clone();
                if self
                    .details
                    .desc_md
                    .as_ref()
                    .is_none_or(|(t, _)| *t != text)
                {
                    // Task keys in it are links to their tasks, opened in a dialog over the page (HA-307, HA-326).
                    let options = Options {
                        resolve_task: Some(super::model::task_resolver(
                            self.client.board().clone(),
                            Some(task.profile_id.clone()),
                        )),
                        ..Options::default()
                    };
                    let md = cx.new(|cx| Markdown::new(text.clone(), options, cx));
                    let router = self.router.clone();
                    md.update(cx, |md, _| {
                        md.on_link(move |target, _, cx| match target {
                            huntaway_markdown::LinkTarget::Task(id) => {
                                if let Some(r) = &router {
                                    r.open_task_modal(id);
                                }
                            }
                            other => crate::app::open_markdown_link(other, cx),
                        })
                    });
                    self.details.desc_md = Some((text, md));
                }
                let md = self.details.desc_md.as_ref().map(|(_, m)| m.clone());
                div().children(md).into_any_element()
            }
        };
        section("Description", right, Some(body)).into_any_element()
    }

    fn edit_description(
        &mut self,
        desc: &str,
        large: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = if large { 18 } else { 10 };
        let input = cx.new(|cx| {
            TextArea::new(window, cx)
                .with_text(desc)
                .with_style(InputStyle {
                    min_lines: rows,
                    max_height: Some(px(rows as f32 * 19.5 + 16. + 2.)),
                    ..InputStyle::textarea()
                })
                .with_keys(Keys {
                    secondary_enter: EnterKey::Emit,
                    ..Keys::area()
                })
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.subscribe_in(&input, window, |view, _, e: &InputEvent, _, cx| {
            if let InputEvent::Submit(huntaway_editor::Submit::SecondaryEnter) = e {
                view.save_description(cx);
            }
        })
        .detach();
        self.details.desc = Some((input, desc.to_owned()));
        self.details.desc_err = None;
        cx.notify();
    }

    fn save_description(&mut self, cx: &mut Context<Self>) {
        let Some((input, _)) = self.details.desc.clone() else {
            return;
        };
        let text = input.read(cx).text();
        let board = self.client.board().get();
        let Some(task) = self.task(&board) else {
            return;
        };
        self.details.desc_err = None;
        self.update_task(
            &task,
            json!({ "description": text }),
            cx,
            |v, r, _| match r {
                Ok(_) => v.details.desc = None,
                Err(Some(why)) => {
                    v.details.desc_err = Some(format!("Couldn't save the description: {why}"))
                }
                Err(None) => {}
            },
        );
    }

    /// The task's status, to move it on (`StatusSection`), with what it waits for.
    fn status_section(
        &mut self,
        task: &HostItem<Task>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        // `grid gap-0.5` of `py-1.5` rows of 12.5px text on 1.5: 30.75px each, 32.75 apart, from half a pixel down (the
        // section's padding and title above them), each snapped as Chromium snaps it.
        let rows =
            huntaway_widgets::text::chromium_rows(model::STATUSES.len(), 0.5, 32.75, 6., 12.5, 1.5);
        let mut list = div().flex().flex_col();
        let last = model::STATUSES.len() - 1;
        for (i, ((s, label), (h, pad))) in model::STATUSES.into_iter().zip(rows).enumerate() {
            // The gap is between rows: the last has none under it.
            let h = if i == last { h - 2. } else { h };
            let active = task.status == s;
            let this = this.clone();
            let t = task.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("status-{}", s.as_str())))
                    .h(px(h))
                    .flex_none()
                    .child(
                        div()
                            .h(px(h - 2.))
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .rounded(px(6.))
                            .px(px(8.))
                            .pt(px(pad))
                            .text_px(12.5)
                            .line_height(px(18.75))
                            .when(active, |d| d.bg(theme::raised()).text_color(theme::fg()))
                            .when(!active, |d| {
                                d.text_color(theme::muted())
                                    .hover(|h| h.bg(white(0.03)).text_color(theme::fg()))
                            })
                            .child(
                                div()
                                    .h(px(18.75))
                                    .flex()
                                    .items_center()
                                    .child(status_icon(model::widget_status(s), 13)),
                            )
                            .child(huntaway_a11y::text(label))
                            .when(active && task.running, |d| {
                                d.child(
                                    div()
                                        .ml_auto()
                                        .child(huntaway_widgets::status::running_dot()),
                                )
                            }),
                    )
                    .on_click(move |_, window, cx| {
                        this.update(cx, |v, cx| v.set_status(&t, s, window, cx))
                    })
                    .a11y({
                        let node = huntaway_a11y::Node::new(huntaway_a11y::Role::Button);
                        if active {
                            node.attr("class", "bg-raised text-fg")
                        } else {
                            node
                        }
                    }),
            );
        }
        let resolution = (task.status == Status::Done).then(|| {
            let current = task.resolution.unwrap_or(Resolution::Done);
            let mut seg = div()
                .ml_auto()
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .p(px(2.));
            for r in Resolution::ALL {
                let this = this.clone();
                let t = task.clone();
                let label = match r {
                    Resolution::Done => "Done",
                    Resolution::NotDone => "Not done",
                    Resolution::WontFix => "Won't fix",
                };
                seg = seg.child(
                    div()
                        .id(SharedString::from(format!("resolution-{}", r.as_str())))
                        .flex()
                        .items_center()
                        .h(px(24.))
                        .rounded(px(4.))
                        .px(px(8.))
                        .text_tw_xs()
                        .when(r == current, |d| {
                            d.bg(theme::raised()).text_color(theme::fg())
                        })
                        .when(r != current, |d| {
                            d.text_color(theme::muted())
                                .hover(|h| h.text_color(theme::fg()))
                        })
                        .child(huntaway_a11y::text(label))
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.change(
                                    &t,
                                    "status",
                                    json!({ "resolution": r.as_str() }),
                                    true,
                                    cx,
                                )
                            })
                        })
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                .pressed(r == current),
                        ),
                );
            }
            div()
                .mt(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_px(12.)
                .child(
                    div()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Resolution")),
                )
                .child(seg)
        });
        let body = div()
            .child(list)
            .children(resolution)
            .children(self.status_notes(task, window))
            // G3.5: more rounds of fixes, once the review's are used up (`MoreFixRounds`).
            .children(
                (task.status == Status::NeedsAttention)
                    .then(|| crate::review::more_fix_rounds(&self.client, task, window, cx))
                    .flatten(),
            )
            .children(self.part_error("status"));
        section("Status", None, Some(body.into_any_element())).into_any_element()
    }

    /// What the task is waiting for, beside its status (`StatusNotes`).
    fn status_notes(&self, task: &HostItem<Task>, _window: &Window) -> Vec<AnyElement> {
        let boxed = |text: String| {
            div()
                .mt(px(8.))
                .rounded(px(6.))
                .bg(white(0.03))
                .px(px(10.))
                .py(px(8.))
                .text_px(12.)
                .line_height(px(18.))
                .text_color(theme::muted())
                .child(huntaway_a11y::text(text))
                .into_any_element()
        };
        let mut out = vec![];
        if model::merge_queued(task) {
            // G2.3: a stack level waits for the one below it (`useStackWait`).
            let board = self.client.board().get();
            out.push(boxed(crate::stacks::stack_wait(task, &board).unwrap_or_else(|| {
                "Queued to merge. Another task in this project is merging; this one starts when it's done.".into()
            })));
        }
        if model::merge_awaits_approval(task) {
            out.push(boxed(if task.running {
                "The merge waits for your approval. Its agent is summarizing what will be merged; then you're asked to approve or deny it in its thread.".into()
            } else {
                "The merge waits for your approval: approve or deny it in its thread. Its agent can't merge until you approve.".into()
            }));
        }
        if model::rejoins_merge(task) {
            out.push(boxed("Stepped out of the merge queue to make changes, so the tasks behind it could merge. It rejoins the end of the queue when its agent is done, unless you move it to another column first.".into()));
        }
        if model::dependency_queued(task) {
            out.push(boxed(
                "Queued. Its agent starts once the tasks it depends on are merged.".into(),
            ));
        }
        if let Some(reason) = &task.attention_reason {
            out.push(
                div()
                    .mt(px(8.))
                    .rounded(px(6.))
                    .bg(alpha(
                        theme::status(huntaway_widgets::Status::NeedsAttention),
                        0.08,
                    ))
                    .px(px(10.))
                    .py(px(8.))
                    .text_px(12.)
                    .text_color(alpha(tw::amber_200(), 0.9))
                    .child(huntaway_a11y::text(reason.clone()))
                    .into_any_element(),
            );
        }
        if let Some(at) = &task.remind_at {
            let mut text = format!("Reminder {at}");
            if let Some(r) = &task.reminder {
                text += &format!("\n{r}");
            }
            out.push(boxed(text));
        }
        out
    }

    /// Moves the task: to Done only once asked if its work isn't merged (ConfirmDone's `tasks.unmerged`); into In
    /// progress starts its agent, if it has none yet.
    fn set_status(
        &mut self,
        task: &HostItem<Task>,
        status: Status,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.details.errs.remove("status");
        let checks = status == Status::Done
            && task.status != Status::Done
            && task.kind == TaskKind::Task
            && task.project_id.is_some()
            && task.task_type.is_none();
        if !checks {
            self.move_task(task, status, cx);
            return;
        }
        let client = self.client.clone();
        let t = task.clone();
        cx.spawn_in(window, async move |this, cx| {
            let unmerged = client
                .call(&t.host_id, "tasks.unmerged", json!({ "id": t.id }))
                .await
                .ok()
                .and_then(|v| v.get("unmerged").and_then(serde_json::Value::as_bool))
                .unwrap_or(false);
            this.update_in(cx, |v, window, cx| {
                if unmerged {
                    v.ask_done(&t, window, cx);
                } else {
                    v.move_task(&t, Status::Done, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn move_task(&mut self, task: &HostItem<Task>, status: Status, cx: &mut Context<Self>) {
        let board = self.client.board().get();
        let host = board.hosts.iter().find(|h| h.id == *task.host_id);
        let agents = host.is_some_and(|h| h.connected && h.agents != Some(false));
        let starts = status == Status::InProgress
            && task.status != Status::InProgress
            && task.session_id.is_none()
            && !task.running
            && agents;
        let t = task.clone();
        self.update_task(
            task,
            json!({ "status": status.as_str() }),
            cx,
            move |v, r, cx| match r {
                Ok(_) if starts => v.mutate(
                    &t.host_id,
                    "tasks.send",
                    json!({ "id": t.id, "text": "" }),
                    cx,
                    |v, r, _| {
                        if let Err(Some(why)) = r {
                            v.details.errs.insert("status", why);
                        }
                    },
                ),
                Err(Some(why)) => {
                    v.details.errs.insert("status", why);
                }
                _ => {}
            },
        );
    }

    fn ask_done(&mut self, task: &HostItem<Task>, window: &mut Window, cx: &mut Context<Self>) {
        let board = self.client.board().get();
        let project = model::project_of(&board, &task.host_id, task);
        let base = task
            .base_branch
            .clone()
            .or_else(|| project.and_then(|p| p.base_branch.clone()))
            .unwrap_or_else(|| "its base branch".into());
        let pr = task
            .pr_url
            .as_deref()
            .map(|u| {
                format!(
                    " (its pull request {} isn't merged)",
                    huntaway_widgets::links::pr_label(u)
                )
            })
            .unwrap_or_default();
        let body = format!(
            "{} {} has work that isn't merged into {base}{pr}. Moving it to Done doesn't merge it: Ready for merge has its agent do that. Its branch and worktree are kept.",
            task.key, task.title
        );
        let this = cx.entity();
        let close = this.clone();
        let t = task.clone();
        let modal = cx.new(|_| {
            ConfirmModal::new(
                "Move to Done without merging?",
                vec![body.into()],
                "Move to Done",
                move |_, cx| {
                    this.update(cx, |v, cx| v.move_task(&t, Status::Done, cx));
                    gpui::Task::ready(Ok(()))
                },
                move |_, cx| {
                    close.update(cx, |v, cx| {
                        v.details.confirm = None;
                        cx.notify();
                    })
                },
            )
        });
        let _ = window;
        self.details.confirm = Some(modal);
        cx.notify();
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
        // HE-120: the set of tasks across repositories it's in (sets.rs).
        out.extend(crate::sets::set_section(task, board, self.router.as_ref()));
        if fx.group_task
            || model::task_labels(task).contains(&huntaway_protocol::domain::DocumentLabel::Plan)
        {
            out.push(self.created_tasks_section(task, board, cx));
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
                        div().mono().text_px(11.).child(huntaway_a11y::text(w)),
                    )
                }));
            out.push(section("Scratch", None, Some(body.into_any_element())).into_any_element());
        }
        if fx.pens_thread {
            out.push(section("Pens thread", None, Some(note("This profile's pens thread: one lasting conversation that arranges the pens, the tabs over the profile's board. Tell it what you're working on and it sets them up; it doesn't change the tasks themselves unless you ask.").into_any_element())).into_any_element());
        }
        if fx.pen_thread {
            out.push(section("Pen thread", None, Some(note("The pen's own thread: one lasting conversation about the pen's tasks. Its agent is told which tasks are in the pen, puts the tasks it creates there, and keeps notes on what the pen is for. It's renamed with the pen, and deleted with it.").into_any_element())).into_any_element());
        }
        if fx.stack_thread {
            out.push(section("Stack thread", None, Some(note("The stack's own thread: one lasting conversation that manages the stack as a whole. Message it to restack the levels onto each other, push them or set their pull requests right; the levels' agents hand it that work too. Its agent is told the levels, their branches and worktrees each time it starts.").into_any_element())).into_any_element());
        }
        if fx.learning_thread {
            out.push(section("Learning thread", None, Some(note("A learning subject's thread: one lasting conversation in which its agent teaches you the subject and questions you on it.").into_any_element())).into_any_element());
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
        // G2.3: the task a stack level lands after (`StackedOnSection`).
        if crate::stacks::stacked_below_id(task).is_some() {
            let router = self.router.clone();
            out.push(
                section(
                    crate::stacks::stacked_on_title(task),
                    None,
                    Some(crate::stacks::stacked_on_section(
                        task,
                        board,
                        &self.client,
                        move |id, _, _| {
                            if let Some(r) = &router {
                                r.open_task(id, None, false);
                            }
                        },
                    )),
                )
                .into_any_element(),
            );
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
            follow_field(
                &self.details.preview,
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
                        .child(huntaway_widgets::links::preview_dot(u, false, true))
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
        if task.kind == TaskKind::Task && fx.code {
            follow_field(
                &self.details.pr,
                task.pr_url.as_deref().unwrap_or(""),
                window,
                cx,
            );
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
                .children(self.failed_checks(task, window, cx));
            out.push(
                section("Pull request", right, Some(body.into_any_element())).into_any_element(),
            );
        }
        if fx.code {
            out.push(self.worktree_section(task, project.map(|p| &*p.item), window, cx));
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
                            .on_click(move |_, window, cx| {
                                del.update(cx, |v, cx| v.ask_delete(&t, window, cx))
                            }),
                    )
                    .into_any_element(),
            );
        }
        out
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

    fn ask_delete(&mut self, task: &HostItem<Task>, _window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let close = this.clone();
        let t = task.clone();
        let client = self.client.clone();
        let delete_branch = self.details.delete_branch;
        let modal = cx.new(|_| {
            ConfirmModal::new(
                "Delete task",
                vec!["This stops any running agent, deletes the thread, and removes its worktree, discarding any uncommitted changes.".into()],
                "Delete",
                move |window, cx| {
                    let client = client.clone();
                    let t = t.clone();
                    let this = this.clone();
                    window.spawn(cx, async move |cx| {
                        let r = client
                            .mutate(&t.host_id, "tasks.delete", json!({ "id": t.id, "delete_branch": delete_branch }))
                            .await;
                        match r {
                            Err(e) if !e.is_tagged("NotFound") => {
                                Err(model::error_text(&e).unwrap_or_default())
                            }
                            _ => {
                                cx.update(|_, cx| this.read(cx).close()).ok();
                                Ok(())
                            }
                        }
                    })
                },
                move |_, cx| {
                    close.update(cx, |v, cx| {
                        v.details.confirm = None;
                        cx.notify();
                    })
                },
            )
            .danger()
        });
        self.details.confirm = Some(modal);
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
            let mut list = div().flex().flex_col().gap(px(4.));
            for (i, l) in links.iter().enumerate() {
                let this = this.clone();
                let t = task.clone();
                let rest: Vec<_> = links
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, l)| l.clone())
                    .collect();
                let url = l.url.clone();
                let group = SharedString::from(format!("link-{i}"));
                list = list.child(
                    div()
                        .id(SharedString::from(format!("asana-{i}")))
                        .group(group.clone())
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .py(px(2.))
                        .text_px(12.5)
                        .text_color(theme::muted())
                        .child(
                            div()
                                .id(SharedString::from(format!("asana-link-{i}")))
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(px(4.))
                                .hover(|s| s.text_color(theme::fg()))
                                .on_click(move |_, _, cx| cx.open_url(&url))
                                .child(huntaway_widgets::agent::asana_mark(11.))
                                .child(div().truncate().child(if l.title.is_empty() {
                                    l.url.clone()
                                } else {
                                    l.title.clone()
                                })),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("unlink-{i}")))
                                .flex()
                                .flex_none()
                                .size(px(20.))
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .hover(|s| s.bg(white(0.05)))
                                .tooltip(huntaway_widgets::tooltip::text("Unlink"))
                                .child(icon(Icon::X, 11., theme::faint()))
                                .on_click(move |_, _, cx| {
                                    let rest = rest.clone();
                                    this.update(cx, |v, cx| {
                                        v.change(
                                            &t,
                                            "asana",
                                            json!({ "external_links": rest }),
                                            true,
                                            cx,
                                        )
                                    })
                                }),
                        ),
                );
            }
            body = body.child(list);
        }
        if can_link {
            let this = this.clone();
            body = body.child(
                div().flex().child(
                    Button::new("link-asana")
                        .small()
                        .icon(Icon::Link2, 12.)
                        .label("Link Asana task…")
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.details.errs.insert(
                                    "asana",
                                    "Finding an Asana task isn't in the GPUI board yet: link it from the web UI.".into(),
                                );
                                cx.notify();
                            })
                        }),
                ),
            );
        }
        let body = body.children(self.details.errs.get("asana").cloned().map(error));
        section("Asana", None, Some(body.into_any_element())).into_any_element()
    }

    /// The tasks a plan's (or a group task's) agent created (`CreatedTasksSection`), with how many are done. A group
    /// task's split between its group's projects and elsewhere is G2.3's.
    fn created_tasks_section(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = model::is_group_task(task);
        let mut created: Vec<&HostItem<Task>> = board
            .tasks
            .values()
            .filter(|t| {
                t.kind == TaskKind::Task
                    && t.host_id == task.host_id
                    && t.created_by.as_deref() == Some(&task.id)
            })
            .collect();
        created.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        let done = created.iter().filter(|t| t.status == Status::Done).count();
        let label = if created.is_empty() {
            if group {
                "group".to_string()
            } else {
                "plan".to_string()
            }
        } else {
            format!("{done}/{} done", created.len())
        };
        let right = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .text_px(11.5)
            .text_color(theme::accent())
            .child(icon(
                if group {
                    Icon::Folder
                } else {
                    Icon::ClipboardList
                },
                12.,
                theme::accent(),
            ))
            .child(huntaway_a11y::text(label))
            .into_any_element();
        let body: AnyElement = if created.is_empty() {
            note(if group {
                "None yet. Its agent plans the work and creates tasks in the group's projects."
            } else {
                "None yet. Once you're happy with the plan, ask its agent to break it into tasks."
            })
            .into_any_element()
        } else {
            let mut list = div().mx(px(-4.)).flex().flex_col().gap(px(2.));
            for t in created {
                let open = t.id.clone();
                let router = self.router.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("created-{}", t.id)))
                        .flex()
                        .w_full()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(4.))
                        .px(px(4.))
                        .py(px(4.))
                        .text_px(12.5)
                        .hover(|s| s.bg(theme::raised()))
                        .on_click(move |_, _, _| {
                            if let Some(r) = &router {
                                r.open_task(&open, None, false);
                            }
                        })
                        .child(status_icon(model::widget_status(t.status), 13))
                        .child(
                            div()
                                .flex_none()
                                .mono()
                                .text_px(11.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(t.key.clone())),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(t.title.clone())),
                        )
                        .when(t.running, |d| {
                            d.child(huntaway_widgets::status::running_dot())
                        }),
                );
            }
            list.into_any_element()
        };
        let _ = cx;
        section("Tasks", Some(right), Some(body)).into_any_element()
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

    /// The task's dependencies, with removing them and adding one (`Dependencies`); `list_only` leaves out adding.
    fn dependencies(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        list_only: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let project = model::project_of(board, &task.host_id, task).map(|p| &*p.item);
        let deps = model::dependencies(board, task);
        let mut body = div().flex().flex_col().gap(px(8.));
        if deps.is_empty() {
            body = body.child(faint("Starts whenever it's moved to In progress."));
        } else {
            let mut list = div().flex().flex_col().gap(px(2.));
            for d in &deps {
                let this = this.clone();
                let t = task.clone();
                let rest: Vec<String> = task
                    .depends_on
                    .iter()
                    .filter(|id| **id != d.id)
                    .cloned()
                    .collect();
                let group = SharedString::from(format!("dep-{}", d.id));
                let open = d.id.clone();
                let router = self.router.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("dep-row-{}", d.id)))
                        .group(group.clone())
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .px(px(4.))
                        .py(px(4.))
                        .text_px(12.5)
                        .hover(|s| s.bg(white(0.03)))
                        .child(status_icon(model::widget_status(d.status), 13))
                        .child(
                            div()
                                .id(SharedString::from(format!("dep-open-{}", d.id)))
                                .flex()
                                .min_w_0()
                                .flex_1()
                                .items_center()
                                .gap(px(6.))
                                .on_click(move |_, _, _| {
                                    if let Some(r) = &router {
                                        r.open_task(&open, None, false);
                                    }
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .mono()
                                        .text_px(11.5)
                                        .text_color(theme::faint())
                                        .child(model::task_key(d, project)),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_color(theme::muted())
                                        .group_hover(group.clone(), |s| s.text_color(theme::fg()))
                                        .child(huntaway_a11y::text(d.title.clone())),
                                ),
                        )
                        .when(model::is_merged(d), |r| {
                            r.child(
                                div()
                                    .flex_none()
                                    .text_px(11.)
                                    .text_color(theme::status(huntaway_widgets::Status::Done))
                                    .child(huntaway_a11y::text("merged")),
                            )
                        })
                        .when(!list_only, |r| {
                            r.child(
                                div()
                                    .id(SharedString::from(format!("dep-remove-{}", d.id)))
                                    .flex_none()
                                    .invisible()
                                    .group_hover(group, |s| s.visible())
                                    .tooltip(huntaway_widgets::tooltip::text(
                                        "Remove this dependency",
                                    ))
                                    .child(icon(Icon::X, 12., theme::faint()))
                                    .on_click(move |_, _, cx| {
                                        let rest = rest.clone();
                                        this.update(cx, |v, cx| {
                                            v.change(
                                                &t,
                                                "deps",
                                                json!({ "depends_on": rest }),
                                                true,
                                                cx,
                                            )
                                        })
                                    }),
                            )
                        }),
                );
            }
            body = body.child(list);
        }
        let unmet = deps.iter().filter(|d| !model::is_merged(d)).count();
        if unmet > 0
            && !model::dependency_queued(task)
            && !task.running
            && !matches!(task.status, Status::Done | Status::ReadyForMerge)
        {
            body = body.child(div().text_px(12.).text_color(theme::faint()).child(
                huntaway_a11y::text("Moved to In progress, it waits for these to be merged before its agent starts."),
            ));
        }
        let candidates = model::dependency_candidates(board, task);
        if !list_only && !candidates.is_empty() {
            let mut options = vec![SelectOption::new("", "Add a task it depends on…")];
            options.extend(candidates.iter().map(|c| {
                SelectOption::new(
                    c.id.clone(),
                    format!("{} {}", model::task_key(c, project), c.title),
                )
            }));
            let t = task.clone();
            let this = this.clone();
            body = body.child(
                Select::new("add-dependency", "", options)
                    .w_full()
                    .h(px(28.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::line())
                    .bg(theme::panel())
                    .px(px(8.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .on_change(move |v, _, cx| {
                        if v.is_empty() {
                            return;
                        }
                        let mut ids = t.depends_on.clone();
                        ids.push(v.to_string());
                        this.update(cx, |view, cx| {
                            view.change(&t, "deps", json!({ "depends_on": ids }), true, cx)
                        })
                    }),
            );
        }
        body.children(self.details.errs.get("deps").cloned().map(error))
            .into_any_element()
    }

    /// Fix broken checks for an open task's pull request (`FailedChecks`), with its failed checks as last read.
    fn failed_checks(
        &mut self,
        task: &HostItem<Task>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pr = task.pr_url.as_ref()?;
        if task.status == Status::Done {
            return None;
        }
        let _ = pr;
        let this = cx.entity();
        let busy = self.details.fix_busy;
        let t = task.clone();
        let button = move || {
            let this = this.clone();
            let t = t.clone();
            Button::new("fix-checks")
                .small()
                .disabled(busy)
                .title("Read the pull request's checks now and send the agent the failed ones, with the ends of their logs, asking it to fix them and push")
                .when(busy, |b| b.child(huntaway_widgets::loading::spinner(12., theme::fg())))
                .label("Fix broken checks")
                .on_click(move |_, _, cx| {
                    this.update(cx, |v, cx| {
                        v.details.fix_busy = true;
                        v.details.errs.remove("checks");
                        v.mutate(&t.host_id, "tasks.fixChecks", json!({ "id": t.id }), cx, |v, r, _| {
                            v.details.fix_busy = false;
                            match r {
                                Ok(value) => {
                                    v.details.sent_head = value
                                        .get("pr_checks")
                                        .and_then(|c| c.get("head"))
                                        .and_then(|h| h.as_str())
                                        .map(str::to_owned)
                                }
                                Err(Some(why)) => {
                                    v.details.errs.insert("checks", why);
                                }
                                Err(None) => {}
                            }
                        })
                    })
                })
        };
        let now = huntaway_widgets::time::now_ms();
        let ago = |at: &str| {
            crate::data::parse_time(at)
                .map(|ms| huntaway_widgets::time::time_ago(ms, now))
                .unwrap_or_default()
        };
        let err = self.details.errs.get("checks").cloned().map(error);
        let Some(checks) = model::failed_checks(task) else {
            let last = model::pr_checks(task);
            let line = match last {
                Some(c) => format!(
                    "Checks {} on {} as last read, {}",
                    match c.outcome {
                        huntaway_protocol::domain::PrChecksOutcome::Failed => "failed",
                        huntaway_protocol::domain::PrChecksOutcome::Passed => "passed",
                        huntaway_protocol::domain::PrChecksOutcome::Pending => "pending",
                        huntaway_protocol::domain::PrChecksOutcome::None => "none",
                    },
                    c.head.chars().take(7).collect::<String>(),
                    ago(&c.since)
                ),
                None => "Reads the pull request's checks now".into(),
            };
            return Some(
                div()
                    .mt(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(button())
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_px(11.)
                                    .line_height(px(16.5))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(line)),
                            ),
                    )
                    .children(err)
                    .into_any_element(),
            );
        };
        let n = checks.failed.len() as i64 + checks.more_failed;
        let mut list = div().mt(px(6.)).flex().flex_col().gap(px(2.));
        for (i, c) in checks.failed.iter().enumerate() {
            let url = c.url.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("check-{i}")))
                    .flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(6.))
                    .child(
                        div()
                            .truncate()
                            .text_color(theme::fg())
                            .when(url.is_some(), |d| d.hover(|s| s.underline()))
                            .child(huntaway_a11y::text(c.name.clone())),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(c.conclusion.replace('_', " ")),
                    )
                    .on_click(move |_, _, cx| {
                        if let Some(u) = &url {
                            cx.open_url(u);
                        }
                    }),
            );
        }
        if checks.more_failed > 0 {
            list = list.child(div().text_color(theme::faint()).child(huntaway_a11y::text(
                format!("and {} more", checks.more_failed),
            )));
        }
        let sent = self.details.sent_head.as_deref() == Some(checks.head.as_str());
        Some(
            div()
                .mt(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(alpha(tw::red_500(), 0.2))
                .bg(alpha(tw::red_500(), 0.06))
                .p(px(8.))
                .text_px(12.)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(tw::red_300())
                        .child(icon(Icon::CircleX, 12., tw::red_300()))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .child(huntaway_a11y::text(format!(
                                    "{n} check{} failed on",
                                    if n == 1 { "" } else { "s" }
                                )))
                                .child(
                                    div()
                                        .mono()
                                        .text_px(11.5)
                                        .child(checks.head.chars().take(7).collect::<String>()),
                                ),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .flex_none()
                                .text_px(11.)
                                .text_color(theme::faint())
                                .child(ago(&checks.since)),
                        ),
                )
                .child(list)
                .child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(button())
                        .when(sent, |d| {
                            d.child(
                                div()
                                    .text_px(11.)
                                    .text_color(theme::muted())
                                    .child(huntaway_a11y::text("Sent to the agent")),
                            )
                        })
                        .when(checks.pending > 0, |d| {
                            d.child(
                                div()
                                    .ml_auto()
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(format!(
                                        "{} still running",
                                        checks.pending
                                    ))),
                            )
                        }),
                )
                .children(err)
                .child(sized_text(window, "", theme::SANS, 12., FontWeight::NORMAL))
                .into_any_element(),
        )
    }

    /// The task's worktree: its state, branch, base and path, and setting it up or tearing it down.
    fn worktree_section(
        &mut self,
        task: &HostItem<Task>,
        project: Option<&huntaway_protocol::domain::Project>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.entity();
        let body: AnyElement = if !task.use_worktree && task.worktree_state == WorktreeState::None {
            let t = task.clone();
            let this = this.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(note("Runs directly in the project repository."))
                .when(project.is_some_and(|p| p.is_git), |d| {
                    d.child(
                        Toggle::new("use-worktree", false, "Use a worktree").on_change(
                            move |on, _, cx| {
                                this.update(cx, |v, cx| {
                                    v.change(
                                        &t,
                                        "worktree",
                                        json!({ "use_worktree": on }),
                                        false,
                                        cx,
                                    )
                                })
                            },
                        ),
                    )
                })
                .into_any_element()
        } else {
            let state = match task.worktree_state {
                WorktreeState::None if task.branch.is_some() => {
                    "removed (set up again on the next run)".to_string()
                }
                WorktreeState::None => "not created (created on first run)".to_string(),
                s => s.as_str().replace('_', " "),
            };
            let color: gpui::Hsla = match task.worktree_state {
                WorktreeState::Ready => tw::emerald_300().into(),
                WorktreeState::Error => tw::red_300().into(),
                WorktreeState::SettingUp | WorktreeState::TearingDown => {
                    theme::status(huntaway_widgets::Status::InProgress).into()
                }
                WorktreeState::None => theme::muted().into(),
            };
            let busy = self.details.worktree_busy || task.running;
            let mut col = div().flex().flex_col().gap(px(4.)).child(row(
                "State",
                div().text_color(color).child(huntaway_a11y::text(state)),
            ));
            if let Some(b) = &task.branch {
                col = col.child(row(
                    "Branch",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .mono()
                        .text_px(11.5)
                        .child(icon(Icon::GitBranch, 11., theme::muted()))
                        .child(huntaway_a11y::text(b.clone())),
                ));
            }
            if let Some(b) = &task.base_branch {
                col = col.child(row(
                    "Base",
                    div()
                        .mono()
                        .text_px(11.5)
                        .child(huntaway_a11y::text(b.clone())),
                ));
            }
            if let Some(p) = &task.worktree_path {
                let path = p.clone();
                col = col.child(row(
                    "Path",
                    div()
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .mono()
                        .text_px(11.)
                        .child(div().child(huntaway_a11y::text(p.clone())))
                        .child(
                            div()
                                .id("copy-path")
                                .flex_none()
                                .tooltip(huntaway_widgets::tooltip::text("Copy path"))
                                .child(icon(Icon::Copy, 11., theme::faint()))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        path.clone(),
                                    ))
                                }),
                        ),
                ));
            }
            if let Some(e) = &task.worktree_error {
                col = col.child(error(e.clone()).mono().text_px(11.));
            }
            let mut buttons = div().flex().flex_wrap().gap(px(8.)).pt(px(8.));
            if task.worktree_state != WorktreeState::Ready {
                let this = this.clone();
                let t = task.clone();
                buttons = buttons.child(
                    Button::new("setup-worktree")
                        .small()
                        .disabled(busy)
                        .when(self.details.worktree_busy, |b| {
                            b.child(huntaway_widgets::loading::spinner(12., theme::fg()))
                        })
                        .label("Set up")
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.details.worktree_busy = true;
                                v.details.errs.remove("worktree");
                                v.mutate(
                                    &t.host_id,
                                    "git.setupWorktree",
                                    json!({ "id": t.id }),
                                    cx,
                                    |v, r, _| {
                                        v.details.worktree_busy = false;
                                        if let Err(Some(why)) = r {
                                            v.details.errs.insert("worktree", why);
                                        }
                                    },
                                )
                            })
                        }),
                );
            }
            if task.worktree_state == WorktreeState::Ready {
                let this = this.clone();
                let t = task.clone();
                buttons = buttons.child(
                    Button::new("teardown-worktree")
                        .small()
                        .disabled(busy)
                        .label("Tear down…")
                        .on_click(move |_, window, cx| {
                            this.update(cx, |v, cx| v.ask_teardown(&t, window, cx))
                        }),
                );
            }
            if task.worktree_state == WorktreeState::None {
                let this = this.clone();
                let t = task.clone();
                buttons = buttons.child(
                    Button::new("no-worktree")
                        .small()
                        .ghost()
                        .label("Don't use a worktree")
                        .on_click(move |_, _, cx| {
                            this.update(cx, |v, cx| {
                                v.change(
                                    &t,
                                    "worktree",
                                    json!({ "use_worktree": false }),
                                    false,
                                    cx,
                                )
                            })
                        }),
                );
            }
            col.child(buttons).into_any_element()
        };
        let body = div().child(body).children(self.part_error("worktree"));
        section("Worktree", None, Some(body.into_any_element())).into_any_element()
    }

    fn ask_teardown(
        &mut self,
        task: &HostItem<Task>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let close = this.clone();
        let t = task.clone();
        let client = self.client.clone();
        let branch = task.branch.clone().unwrap_or_default();
        let modal = cx.new(|_| {
            ConfirmModal::new(
                "Tear down worktree",
                vec![format!("Runs the project's teardown script, then removes the worktree directory. The branch {branch} is kept unless you delete it, so the agent can pick up where it left off later.").into()],
                "Tear down",
                move |window, cx| {
                    let client = client.clone();
                    let t = t.clone();
                    window.spawn(cx, async move |_| {
                        client
                            .mutate(&t.host_id, "git.teardownWorktree", json!({ "id": t.id, "force": false, "delete_branch": false }))
                            .await
                            .map(|_| ())
                            .map_err(|e| model::error_text(&e).unwrap_or_default())
                    })
                },
                move |_, cx| {
                    close.update(cx, |v, cx| {
                        v.details.confirm = None;
                        cx.notify();
                    })
                },
            )
            .danger()
        });
        self.details.confirm = Some(modal);
        cx.notify();
    }

    /// The task's agent: where it runs, its session, what it has cost, its config (`AgentSection`), collapsible.
    fn agent_section(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = *self.details.agent_open.get_or_insert_with(|| {
            self.store
                .as_ref()
                .and_then(|s| s.raw(COLLAPSED_KEY))
                .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
                .and_then(|v| v.get("agent").and_then(serde_json::Value::as_bool))
                .is_some_and(|collapsed| !collapsed)
        });
        let this = cx.entity();
        let heading = super::section::collapsible_heading("Agent", open);
        let toggle = div()
            .id("agent-toggle")
            .child(heading)
            .on_click(move |_, _, cx| {
                this.update(cx, |v, cx| {
                    let on = !open;
                    v.details.agent_open = Some(on);
                    if let Some(s) = &v.store {
                        let mut kept = s
                            .raw(COLLAPSED_KEY)
                            .and_then(|v| {
                                serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(
                                    &v,
                                )
                                .ok()
                            })
                            .unwrap_or_default();
                        kept.insert("agent".into(), json!(!on));
                        s.set_raw(
                            COLLAPSED_KEY,
                            Some(&serde_json::Value::Object(kept).to_string()),
                        );
                    }
                    cx.notify();
                })
            });
        let body = open.then(|| {
            let config = model::task_config(board, &task.host_id, task);
            let now = huntaway_widgets::time::now_ms();
            let created = crate::data::parse_time(&task.created_at)
                .map(|ms| huntaway_widgets::time::time_ago(ms, now))
                .unwrap_or_default();
            div()
                .when(board.hosts.len() > 1, |d| {
                    let host = board.hosts.iter().find(|h| h.id == *task.host_id);
                    d.child(row(
                        "Host",
                        host.map_or_else(
                            || task.host_id.chars().take(8).collect(),
                            |h| h.name.clone(),
                        ),
                    ))
                })
                .child(row(
                    "Session",
                    match &task.session_id {
                        Some(s) => div()
                            .mono()
                            .text_px(11.)
                            .child(huntaway_a11y::text(s.clone())),
                        None => div().child(huntaway_a11y::text("—")),
                    },
                ))
                .child(row(
                    "Cost",
                    model::cost(task.cost_usd).unwrap_or_else(|| "—".into()),
                ))
                .children(config.map(|c| row("Config", c.name.clone())).or_else(|| {
                    task.session_id
                        .as_ref()
                        .map(|_| row("Config", "Claude's default config"))
                }))
                .when(!task.auto_allow.is_empty(), |d| {
                    d.child(row("Allowed", task.auto_allow.join(", ")))
                })
                .child(row("Created", created))
                .into_any_element()
        });
        super::section::section_node(
            div()
                .flex_none()
                .border_b_1()
                .border_color(theme::line())
                .px(px(16.))
                .py(px(16.)),
            div()
                .flex()
                .items_center()
                .justify_between()
                .when(open, |d| d.mb(px(10.)))
                .child(toggle),
        )
        .children(body)
        .into_any_element()
    }

    /// The column beside the thread and the other tabs (KeyItems.tsx): what there is to know while following it.
    pub(crate) fn key_items(
        &mut self,
        task: &HostItem<Task>,
        board: &Board,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fx = facts(task);
        let mut col = div().flex().flex_col();
        if !fx.lasting {
            let now = huntaway_widgets::time::now_ms();
            let time = if task.running
                && let Some(start) = task
                    .run_started_at
                    .as_deref()
                    .and_then(crate::data::parse_time)
            {
                huntaway_widgets::time::duration(now - start)
            } else {
                crate::data::parse_time(&task.last_activity_at)
                    .map(|ms| huntaway_widgets::time::time_ago(ms, now))
                    .unwrap_or_default()
            };
            let spent = model::cost(task.cost_usd);
            let line = div()
                .child(huntaway_a11y::open(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                        .attr("data-status", task.status.as_str()),
                ))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_px(12.5)
                .line_height(px(18.75))
                .text_color(theme::fg())
                .child(status_icon(model::widget_status(task.status), 13))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(huntaway_a11y::text(model::status_label(task.status))),
                )
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .text_px(11.5)
                        .text_color(theme::faint())
                        .when(task.running, |d| {
                            d.child(huntaway_widgets::status::running_dot())
                        })
                        .child(huntaway_a11y::text(time))
                        .children(spent.map(|s| format!("· {s}"))),
                );
            let body = div()
                .child(line)
                .children(self.status_notes(task, _window))
                // G3.5: more rounds of fixes (`StatusNotes`' `MoreFixRounds`).
                .children(
                    (task.status == Status::NeedsAttention)
                        .then(|| crate::review::more_fix_rounds(&self.client, task, _window, cx))
                        .flatten(),
                );
            col = col.child(section("Status", None, Some(body.into_any_element())));
        }
        // G3.7: the assistant's tracked work.
        if fx.assistant {
            col = col.child(crate::assistant::tracked::section_of(
                task,
                board,
                &self.client,
                self.store.as_ref(),
                self.router.as_ref(),
                _window,
                cx,
            ));
        }
        col = col.children(todos_section(task));
        // HE-112: the thread's subagents.
        if let Some(thread) = self.thread_entity(task, _window, cx) {
            let reveal = self.to_thread(cx);
            col = col.children(crate::thread::agents::subagents_section(
                &thread,
                self.store.as_ref(),
                reveal,
                _window,
                cx,
            ));
        }
        if task.kind == TaskKind::Task
            && fx.code
            && let Some(url) = &task.pr_url
        {
            let body = div()
                .text_px(12.5)
                .child(huntaway_widgets::links::pr_icon(
                    url.clone(),
                    true,
                    theme::fg(),
                ))
                .children(self.failed_checks(task, _window, cx));
            col = col.child(section("Pull request", None, Some(body.into_any_element())));
        }
        if !fx.lasting
            && let Some(url) = &task.preview_url
        {
            let shown = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .unwrap_or(url)
                .to_owned();
            let u = url.clone();
            let body = div()
                .id("preview-link")
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .text_px(12.5)
                .child(huntaway_widgets::links::preview_dot(
                    url.clone(),
                    false,
                    false,
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::fg())
                        .hover(|s| s.underline())
                        .child(huntaway_a11y::text(shown)),
                )
                .on_click(move |_, _, cx| cx.open_url(&u));
            col = col.child(section("Preview", None, Some(body.into_any_element())));
        }
        // G5.3: the project's workflows, and how each last ran on the task.
        if let Some(list) = crate::workflows::run::workflows_list(&self.client, task, _window, cx) {
            col = col.child(section("Workflows", None, Some(list)));
        }
        if task.kind == TaskKind::Task && fx.code && !task.depends_on.is_empty() {
            col = col.child(section(
                "Depends on",
                None,
                Some(self.dependencies(task, board, true, cx)),
            ));
        }
        // G2.3: the task a stack level lands after (`StackedOnSection`).
        if crate::stacks::stacked_below_id(task).is_some() {
            let router = self.router.clone();
            col = col.child(section(
                crate::stacks::stacked_on_title(task),
                None,
                Some(crate::stacks::stacked_on_section(
                    task,
                    board,
                    &self.client,
                    move |id, _, _| {
                        if let Some(r) = &router {
                            r.open_task(id, None, false);
                        }
                    },
                )),
            ));
        }
        if fx.code && (task.branch.is_some() || task.worktree_error.is_some()) {
            let busy = matches!(
                task.worktree_state,
                WorktreeState::SettingUp | WorktreeState::TearingDown
            );
            let body =
                div()
                    .children(task.branch.clone().map(|b| {
                        div()
                            .flex()
                            .items_start()
                            .gap(px(6.))
                            .mono()
                            .text_px(11.5)
                            .text_color(theme::muted())
                            .child(div().mt(px(2.)).child(
                                huntaway_widgets::links::BranchIcon::new(b.clone(), theme::faint()),
                            ))
                            .child(div().min_w_0().child(huntaway_a11y::text(b)))
                    }))
                    .when(busy || task.worktree_state == WorktreeState::Error, |d| {
                        d.child(
                            div()
                                .mt(px(6.))
                                .text_px(12.)
                                .text_color(if busy {
                                    theme::status(huntaway_widgets::Status::InProgress).into()
                                } else {
                                    gpui::Hsla::from(tw::red_300())
                                })
                                .child(huntaway_a11y::text(format!(
                                    "Worktree {}",
                                    task.worktree_state.as_str().replace('_', " ")
                                ))),
                        )
                    })
                    .children(
                        task.worktree_error
                            .clone()
                            .map(|e| error(e).mt(px(6.)).mono().text_px(11.)),
                    );
            col = col.child(section("Branch", None, Some(body.into_any_element())));
        }
        col.into_any_element()
    }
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

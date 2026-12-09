//! What the board does with a stack (useBoardStacks.tsx): a gathered one's menu, its thread, merging it whole, and the
//! dialog of its title and description.

use gpui::{App, Entity, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};
use huntaway_protocol::domain::Status;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;

use super::card::DraggedStack;
use super::{MergeCheck, Stack, T, group_stacks, merge_check, stack_title};

impl crate::board::TaskBoard {
    fn stack_of(&self, key: &str, cx: &App) -> Option<Stack> {
        group_stacks(&self.tasks(cx).tasks)
            .into_iter()
            .find(|s| s.key == key)
    }

    fn check_of(&self, s: &Stack, cx: &App) -> MergeCheck {
        merge_check(s, &self.app.read(cx).board.tasks)
    }

    /// What a column (or the merge queue) says under a gathered stack dragged over it that can't go there; None when
    /// nothing is, or it can.
    pub fn stack_refused(&self, status: Status, cx: &App) -> Option<String> {
        if !cx.has_active_drag() || self.drop_target.as_ref()?.status != status {
            return None;
        }
        let s = self.stack_of(self.drag_stack.as_deref()?, cx)?;
        if status != Status::ReadyForMerge {
            return Some(
                "A gathered stack only moves to Ready for merge, which merges it. Spread it to move one of its levels."
                    .into(),
            );
        }
        let check = self.check_of(&s, cx);
        (!check.ok).then(|| {
            let why = check.reason.unwrap_or_default();
            format!("The stack can't merge yet. {why}")
        })
    }

    /// Whether what's dragged over column `status` would go there (`overColumn`).
    pub fn over_column(&self, status: Status, cx: &App) -> bool {
        self.drop_target
            .as_ref()
            .is_some_and(|t| t.status == status)
            && self.stack_refused(status, cx).is_none()
    }

    /// The pointer moved, dragging gathered stack `key`, over column `status`.
    pub fn drag_stack_over(&mut self, key: &str, status: Status, cx: &mut gpui::Context<Self>) {
        let target = Some(crate::board::DropTarget {
            status,
            before: None,
        });
        if self.drop_target != target || self.drag_stack.as_deref() != Some(key) {
            self.drop_target = target;
            self.drag_stack = Some(key.to_string());
            cx.notify();
        }
    }

    /// A gathered stack's menu (`menuItems`): Merge the stack, its thread, Spread its cards, its title.
    pub fn open_stack_menu(
        &mut self,
        key: &str,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use huntaway_widgets::menu::MenuItem;
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let view = cx.entity();
        let mut items = Vec::new();
        if s.main.iter().any(|t| t.status != Status::Done) {
            let (view, key) = (view.clone(), s.key.clone());
            let mut item = MenuItem::new("Merge the stack")
                .status(huntaway_widgets::Status::ReadyForMerge)
                .on_select(move |_, cx| view.update(cx, |b, cx| b.merge_stack(&key, cx)));
            // Why it can't yet, under it.
            let check = self.check_of(&s, cx);
            if let (false, Some(why)) = (check.ok, check.reason) {
                item = item.hint(why);
            }
            items.push(item);
        }
        {
            let (view, key) = (view.clone(), s.key.clone());
            items.push(
                MenuItem::new("Open the stack's thread")
                    .divider()
                    .on_select(move |_, cx| view.update(cx, |b, cx| b.open_stack_thread(&key, cx))),
            );
        }
        if let Some(e) = self.extras(cx) {
            let key = s.key.clone();
            items.push(
                MenuItem::new("Spread its cards")
                    .on_select(move |_, cx| e.update(cx, |e, cx| e.set_gathered(&key, false, cx))),
            );
        }
        {
            let (view, key) = (view.clone(), s.key.clone());
            items.push(MenuItem::new("Edit its title and description…").on_select(
                move |window, cx| view.update(cx, |b, cx| b.edit_stack(&key, window, cx)),
            ));
        }
        let title = format!("Stack: {}", stack_title(&s));
        self.show_menu(at, Some(title.into()), items, window, cx);
    }

    /// Moves every open level of the stack's main line to Ready for merge, to merge as one run (`mergeStack`,
    /// `tasks.mergeStack`); or says why not.
    pub fn merge_stack(&mut self, key: &str, cx: &mut gpui::Context<Self>) {
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let check = self.check_of(&s, cx);
        if !check.ok {
            self.drop_err = Some(format!(
                "The stack can't merge yet. {}",
                check.reason.unwrap_or_default()
            ));
            cx.notify();
            return;
        }
        self.drop_err = None;
        cx.notify();
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        let (host, id) = (s.bottom.host_id.to_string(), s.bottom.id.clone());
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "tasks.mergeStack", serde_json::json!({ "id": id }))
                .await;
            if let Err(e) = r {
                let _ = this.update(cx, |b, cx| {
                    b.drop_err = Some(format!(
                        "Couldn't merge the stack: {}",
                        crate::task::model::error_text(&e).unwrap_or_default()
                    ));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// A gathered stack dropped (on Ready for merge, the only place that takes one).
    pub fn drop_stack(&mut self, d: &DraggedStack, cx: &mut gpui::Context<Self>) {
        self.drop_target = None;
        self.drag_stack = None;
        self.end_bin_drag();
        self.merge_stack(&d.key, cx);
    }

    /// Opens the stack's own thread, made the first time (`tasks.stackThread`).
    pub fn open_stack_thread(&mut self, key: &str, cx: &mut gpui::Context<Self>) {
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        self.drop_err = None;
        let (host, id) = (s.bottom.host_id.to_string(), s.bottom.id.clone());
        let app = self.app.clone();
        cx.spawn(async move |this, cx| {
            let r = client
                .mutate(&host, "tasks.stackThread", serde_json::json!({ "id": id }))
                .await;
            let _ = this.update(cx, |b, cx| match r {
                Ok(t) => {
                    if let Some(id) = t["id"].as_str() {
                        app.update(cx, |a, cx| a.open_task(id, cx));
                    }
                }
                Err(e) => {
                    b.drop_err = Some(format!(
                        "Couldn't open the stack's thread: {}",
                        crate::task::model::error_text(&e).unwrap_or_else(|| "it failed".into())
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The dialog of a stack's title and description.
    pub fn edit_stack(&mut self, key: &str, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let Some(s) = self.stack_of(key, cx) else {
            return;
        };
        let client = self.app.read(cx).client.clone();
        let view = cx.entity();
        let d = cx.new(|cx| {
            StackEditDialog::new(
                &s,
                client,
                move |_, cx| {
                    view.update(cx, |b, cx| {
                        b.dialog = None;
                        cx.notify();
                    })
                },
                window,
                cx,
            )
        });
        self.dialog = Some(d.into());
        cx.notify();
    }
}

/// Edits a stack's title and description by hand (which pins them), or has the model write them again
/// (`StackEditModal`, `tasks.updateStack`).
pub struct StackEditDialog {
    bottom: T,
    client: Option<huntaway_client::Client>,
    title: Entity<huntaway_editor::TextInput>,
    description: Entity<huntaway_editor::TextInput>,
    busy: bool,
    error: Option<String>,
    on_close: OnClose,
}

type OnClose = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

impl StackEditDialog {
    pub fn new(
        s: &Stack,
        client: Option<huntaway_client::Client>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let title_text = stack_title(s);
        let title = cx.new(|cx| {
            huntaway_editor::TextInput::new(window, cx)
                .with_text(&title_text)
                .with_label("Title")
        });
        let description = cx.new(|cx| {
            huntaway_editor::TextArea::new(window, cx)
                .with_text(s.bottom.stack_description.as_deref().unwrap_or(""))
                .with_placeholder("What the whole stack is for")
                .with_label("Description")
        });
        let len = title_text.len();
        title.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select(
                huntaway_editor::Selection {
                    anchor: 0,
                    head: len,
                },
                cx,
            );
        });
        cx.observe(&title, |_, _, cx| cx.notify()).detach();
        Self {
            bottom: s.bottom.clone(),
            client,
            title,
            description,
            busy: false,
            error: None,
            on_close: std::rc::Rc::new(on_close),
        }
    }

    fn send(&mut self, body: serde_json::Value, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.busy {
            return;
        }
        let Some(client) = self.client.clone() else {
            (self.on_close)(window, cx);
            return;
        };
        let mut payload = serde_json::json!({ "id": self.bottom.id });
        if let (Some(p), Some(b)) = (payload.as_object_mut(), body.as_object()) {
            p.extend(b.clone());
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let host = self.bottom.host_id.to_string();
        let close = self.on_close.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = client.mutate(&host, "tasks.updateStack", payload).await;
            let _ = this.update_in(cx, |d, window, cx| match r {
                Ok(_) => close(window, cx),
                Err(e) => {
                    d.busy = false;
                    d.error = Some(format!(
                        "Couldn't change the stack: {}",
                        crate::task::model::error_text(&e).unwrap_or_default()
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let title = self.title.read(cx).text().trim().to_string();
        if title.is_empty() {
            return;
        }
        let description = self.description.read(cx).text().trim().to_string();
        self.send(
            serde_json::json!({ "title": title, "description": description }),
            window,
            cx,
        );
    }
}

impl gpui::Render for StackEditDialog {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        use huntaway_widgets::controls::Button;
        use huntaway_widgets::modal::{Modal, modal_footer};
        let this = cx.entity();
        let close = self.on_close.clone();
        let disabled = self.busy || self.title.read(cx).text().trim().is_empty();
        let hint = if self.bottom.stack_pinned {
            "Set by hand: they stay as they are as levels come and go, until a model writes them again."
        } else {
            "A model writes them from the levels' titles and descriptions as the stack changes. Set by hand, they stay as they are."
        };
        let (save, save_click, again) = (this.clone(), this.clone(), this.clone());
        let (cancel, x) = (close.clone(), close.clone());
        Modal::new(
            "stack-edit",
            "The stack's title and description",
            move |w, cx| x(w, cx),
        )
        .max_width(512.)
        .on_submit(move |w, cx| save.update(cx, |d, cx| d.save(w, cx)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(self.title.clone())
                .child(self.description.clone())
                .child(
                    div()
                        .text_px(12.)
                        .line_height(px(18.))
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(hint)),
                )
                .child(
                    modal_footer()
                        .children(self.error.clone().map(|e| {
                            div()
                                .text_tw_xs()
                                .text_color(theme::tw::red_400())
                                .child(huntaway_a11y::text(e))
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    div().mr_auto().child(
                                        Button::new("stack-again")
                                            .ghost()
                                            .label("Write them again")
                                            .disabled(self.busy)
                                            .on_click(move |_, w, cx| {
                                                again.update(cx, |d, cx| {
                                                    d.send(
                                                        serde_json::json!({ "regenerate": true }),
                                                        w,
                                                        cx,
                                                    )
                                                })
                                            }),
                                    ),
                                )
                                .child(
                                    Button::new("stack-cancel")
                                        .ghost()
                                        .label("Cancel")
                                        .on_click(move |_, w, cx| cancel(w, cx)),
                                )
                                .child(
                                    Button::new("stack-save")
                                        .primary()
                                        .label("Save")
                                        .disabled(disabled)
                                        .on_click(move |_, w, cx| {
                                            save_click.update(cx, |d, cx| d.save(w, cx))
                                        }),
                                ),
                        ),
                ),
        )
    }
}

//! Set title… in a card's menu (layout/TitleModal.tsx): renames a task by hand in a dialog. As a rename from its header
//! does, that pins the title, so it no longer follows the task's messages.

use gpui::{AppContext as _, Context, Entity, IntoElement, ParentElement, Styled, Window, div, px};
use huntaway_editor::{InputEvent, TextInput};
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme;
use serde_json::json;

use super::TaskBoard;
use crate::model::HTask;

/// The task being renamed, its field, and why its save failed.
pub struct Renaming {
    task: HTask,
    input: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
}

impl TaskBoard {
    /// Opens the dialog for `task`, its title selected.
    pub fn start_renaming(&mut self, task: HTask, window: &mut Window, cx: &mut Context<Self>) {
        let title = task.title.clone();
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_text(&title)
                .with_name("Title")
                .with_keys(huntaway_editor::Keys {
                    escape: huntaway_editor::EnterKey::Emit,
                    ..huntaway_editor::Keys::field()
                })
        });
        input.update(cx, |i, cx| {
            let all = i.buffer().len();
            i.select(
                huntaway_editor::Selection {
                    anchor: 0,
                    head: all,
                },
                cx,
            );
            i.focus(window, cx);
        });
        cx.subscribe(&input, |b, _, e: &InputEvent, cx| match e {
            InputEvent::Submit(_) => b.save_renaming(cx),
            InputEvent::Escape => b.stop_renaming(cx),
            InputEvent::Changed => cx.notify(),
            _ => {}
        })
        .detach();
        self.renaming = Some(Renaming {
            task,
            input,
            busy: false,
            error: None,
        });
        cx.notify();
    }

    fn stop_renaming(&mut self, cx: &mut Context<Self>) {
        self.renaming = None;
        cx.notify();
    }

    fn save_renaming(&mut self, cx: &mut Context<Self>) {
        let Some(r) = &mut self.renaming else { return };
        let title = r.input.read(cx).text().trim().to_owned();
        if title.is_empty() || r.busy {
            return;
        }
        if title == r.task.title {
            self.stop_renaming(cx);
            return;
        }
        let Some(client) = self.app.read(cx).client.clone() else {
            return;
        };
        r.busy = true;
        r.error = None;
        let (host, id) = (r.task.host_id.to_string(), r.task.id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let done = client
                .mutate(
                    &host,
                    "tasks.update",
                    json!({ "id": id, "patch": { "title": title } }),
                )
                .await;
            let _ = this.update(cx, |b, cx| {
                match done {
                    Ok(_) => b.renaming = None,
                    Err(e) => {
                        if let Some(r) = &mut b.renaming {
                            r.busy = false;
                            r.error = Some(format!(
                                "Couldn't rename the task: {}",
                                crate::app::error_text(&e)
                            ));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The dialog, while a task is being renamed.
    pub fn title_modal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let r = self.renaming.as_ref()?;
        let empty = r.input.read(cx).text().trim().is_empty();
        let view = cx.entity();
        let (close, save) = (view.clone(), view.clone());
        let (cancel, save_click) = (view.clone(), view);
        Some(
            Modal::new(
                "set-title",
                "Set title",
                move |_, cx| close.update(cx, |b, cx| b.stop_renaming(cx)),
            )
            .max_width(448.)
            .on_submit(move |_, cx| save.update(cx, |b, cx| b.save_renaming(cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(r.input.clone())
                    .child(
                        div()
                            .text_px(12.)
                            .line_height(px(18.))
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text(
                                "A title set by hand stays as it is, rather than following your messages.",
                            )),
                    )
                    .child(
                        modal_footer()
                            .when_some(r.error.clone(), |d, err| {
                                d.child(
                                    div()
                                        .text_tw_xs()
                                        .text_color(theme::tw::red_400())
                                        .child(huntaway_a11y::text(err)),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(Button::new("title-cancel").ghost().label("Cancel").on_click(
                                        move |_, _, cx| cancel.update(cx, |b, cx| b.stop_renaming(cx)),
                                    ))
                                    .child(
                                        Button::new("title-save")
                                            .primary()
                                            .label("Save")
                                            .disabled(r.busy || empty)
                                            .on_click(move |_, _, cx| {
                                                save_click.update(cx, |b, cx| b.save_renaming(cx))
                                            }),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
        )
    }
}

use gpui::prelude::FluentBuilder as _;

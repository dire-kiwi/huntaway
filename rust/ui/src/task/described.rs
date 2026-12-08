//! A task's title and description in its Details tab, to edit (view/Title.tsx's `TitleSection`,
//! details/DescriptionSection.tsx).

use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, IntoElement, ParentElement, SharedString,
    Styled, Window, div, prelude::*, px,
};
use huntaway_client::board::HostItem;
use huntaway_editor::{EnterKey, InputEvent, InputStyle, Keys, TextArea, TextInput};
use huntaway_markdown::{Markdown, Options};
use huntaway_protocol::domain::Task;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::TaskView;
use super::details::red_box;
use super::section::{error, faint, section};
use crate::composer::model::split_attachments;

impl TaskView {
    pub(super) fn title_section(
        &mut self,
        task: &HostItem<Task>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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

    pub(super) fn description_section(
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
                // The files attached to it are shown rather than listed (`splitAttachments`).
                let (text, files) = split_attachments(&task.description);
                let has_text = !text.is_empty();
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
                div()
                    .children(md.filter(|_| has_text))
                    .when(!files.is_empty(), |d| {
                        d.child(
                            crate::images::attachments::list(&self.client, &task.host_id, &files)
                                .when(has_text, |d| d.mt(px(8.))),
                        )
                    })
                    .into_any_element()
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
}

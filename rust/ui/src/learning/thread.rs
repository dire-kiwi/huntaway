//! A question on a guide's page, under the passage it's about (apps/web's `components/learning/guide/Thread.tsx`): what
//! was asked, the agent's answer once it has given one, more said under it ([`CommentThread`]), and the box a question
//! is written in ([`AskBox`]).

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, WeakEntity, Window, div, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::Client;
use huntaway_editor::{EnterKey, InputEvent, InputStyle, Keys, Submit, TextArea, TextInput};
use huntaway_protocol::contracts::{GuideComment, GuideFileRef, GuideMessageBy};
use huntaway_protocol::domain::learning_guide::awaits_answer;
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, tw, white};
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::guide::GuideView;
use super::subject::Mds;
use super::text::{brief, place_of};

/// A question being written: where it will be, and what it's about (context.ts's `Draft`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Draft {
    /// The top-level block it's written under; `None` for one on the page as a whole.
    pub block: Option<usize>,
    pub quote: String,
    pub before: Option<String>,
    pub file: Option<GuideFileRef>,
    pub start: Option<i64>,
    pub end: Option<i64>,
    /// What the question starts as ("Check my work on this file.").
    pub text: Option<String>,
}

/// A 24px icon button (`IconButton className="h-6 w-6"`).
pub(crate) fn icon_button(
    id: impl Into<SharedString>,
    i: Icon,
    size: f32,
    title: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let id: SharedString = id.into();
    let group = SharedString::from(format!("ib-{id}"));
    div()
        .id(id)
        .group(group.clone())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(6.))
        .hover(|s| s.bg(white(0.05)))
        .cursor_pointer()
        .tooltip(huntaway_widgets::tooltip::text(title))
        .on_click(on_click)
        .child(icon(i, size, theme::muted()).group_hover(group, |s| s.text_color(theme::fg())))
        .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title(title))
        .into_any_element()
}

/// The passage over a question: where it is in an editor, and a line of it.
pub(crate) fn quote_el(quote: &str, place: Option<String>) -> Option<AnyElement> {
    if quote.is_empty() && place.is_none() {
        return None;
    }
    let in_file = place.is_some();
    Some(
        div()
            .mb(px(8.))
            .border_l_2()
            .border_color(alpha(theme::accent(), 0.5))
            .pl(px(8.))
            .text_px(12.)
            .line_height(huntaway_widgets::text::line(1.7))
            .text_color(theme::muted())
            .children(place.map(|p| {
                div()
                    .font_family(theme::MONO)
                    .text_px(11.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(p))
            }))
            .when(!quote.is_empty(), |d| {
                d.child(
                    div()
                        .when(in_file, |d| d.font_family(theme::MONO).text_px(11.5))
                        .child(huntaway_a11y::text(brief(quote, 140))),
                )
            })
            .into_any_element(),
    )
}

/// A box to write in (Thread.tsx's `Box`): Ctrl+Enter sends, Escape gives up.
#[allow(clippy::too_many_arguments)]
fn writing_box(
    input: &Entity<TextInput>,
    id: &str,
    action: &'static str,
    busy: bool,
    error: Option<String>,
    ready: bool,
    on_send: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(input.clone())
        .children(error.map(|e| {
            div()
                .text_px(12.)
                .text_color(tw::red_400())
                .child(huntaway_a11y::text(e))
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new(SharedString::from(format!("{id}-send")))
                        .small()
                        .primary()
                        .disabled(!ready || busy)
                        .label(action)
                        .on_click(move |_, w, cx| on_send(w, cx)),
                )
                .child(
                    Button::new(SharedString::from(format!("{id}-cancel")))
                        .small()
                        .ghost()
                        .label("Cancel")
                        .on_click(move |_, w, cx| on_cancel(w, cx)),
                )
                .child(
                    div()
                        .ml_auto()
                        .text_px(11.)
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text("Ctrl+Enter")),
                ),
        )
        .into_any_element()
}

fn area(
    placeholder: &'static str,
    start: &str,
    window: &mut Window,
    cx: &mut Context<TextInput>,
) -> TextInput {
    TextArea::new(window, cx)
        .with_style(InputStyle {
            min_lines: 3,
            font_size: px(13.),
            line_height: px(22.1),
            background: Some(theme::bg().into()),
            ..InputStyle::textarea()
        })
        .with_keys(Keys {
            secondary_enter: EnterKey::Emit,
            escape: EnterKey::Emit,
            ..Keys::area()
        })
        .with_placeholder(placeholder)
        .with_text(start)
}

/// The box a new question is written in, under the block it's about.
pub struct AskBox {
    guide: WeakEntity<GuideView>,
    client: Client,
    host: String,
    subject: String,
    page: String,
    draft: Draft,
    input: Entity<TextInput>,
    busy: bool,
    error: Option<String>,
}

impl AskBox {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        guide: WeakEntity<GuideView>,
        client: Client,
        host: String,
        subject: String,
        page: String,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let start = draft.text.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            area(
                "What do you want explained? The subject's agent answers here.",
                &start,
                window,
                cx,
            )
        });
        cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::Submit(Submit::SecondaryEnter) => this.send(cx),
            InputEvent::Escape => this.cancel(cx),
            InputEvent::Changed => cx.notify(),
            _ => {}
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        Self {
            guide,
            client,
            host,
            subject,
            page,
            draft,
            input,
            busy: false,
            error: None,
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        let _ = self.guide.update(cx, |g, cx| g.set_draft(None, cx));
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text();
        if text.trim().is_empty() || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let d = &self.draft;
        let mut anchor = json!({});
        if let Some(b) = d.before.as_ref().filter(|b| !b.is_empty()) {
            anchor["before"] = json!(b);
        }
        if let Some(f) = &d.file {
            anchor["file"] = json!(f);
        }
        if let Some(s) = d.start {
            anchor["start"] = json!(s);
        }
        if let Some(e) = d.end {
            anchor["end"] = json!(e);
        }
        let run = super::mutate(
            &self.client,
            &self.host,
            "learning.ask",
            json!({ "id": self.subject, "question": { "page": self.page, "quote": d.quote, "anchor": anchor, "text": text } }),
        );
        // Detached: it goes on with the guide left.
        cx.spawn(async move |this, cx| {
            let r = run.await;
            let _ = this.update(cx, |b, cx| {
                b.busy = false;
                match r {
                    Ok(_) => {
                        let _ = b.guide.update(cx, |g, cx| g.set_draft(None, cx));
                    }
                    Err(e) => {
                        b.error = Some(if e.is_empty() {
                            "The question wasn't sent".into()
                        } else {
                            e
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for AskBox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = !self.input.read(cx).text().trim().is_empty();
        let t1 = cx.entity().downgrade();
        let t2 = t1.clone();
        div()
            .rounded(px(8.))
            .border_1()
            .border_color(alpha(theme::accent(), 0.4))
            .line_height(huntaway_widgets::text::line(1.7))
            .bg(theme::panel())
            .p(px(12.))
            .child(
                div()
                    .mb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(12.)
                    .line_height(huntaway_widgets::text::line(1.7))
                    .text_color(theme::fg())
                    .child(icon(Icon::MessageCircleQuestion, 13., theme::accent()))
                    .child(huntaway_a11y::text("Ask about this")),
            )
            .children(quote_el(
                &self.draft.quote,
                place_of(self.draft.file.as_ref(), self.draft.start, self.draft.end),
            ))
            .child(writing_box(
                &self.input,
                "ask",
                "Ask",
                self.busy,
                self.error.clone(),
                ready,
                move |_, cx| {
                    let _ = t1.update(cx, |b, cx| b.send(cx));
                },
                move |_, cx| {
                    let _ = t2.update(cx, |b, cx| b.cancel(cx));
                },
            ))
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .attr("data-testid", "guide-ask"),
            )
    }
}

/// A question with what was said under it.
pub struct CommentThread {
    guide: WeakEntity<GuideView>,
    client: Client,
    host: String,
    pub comment: GuideComment,
    can_ask: bool,
    active: bool,
    open: bool,
    reply: Option<Entity<TextInput>>,
    busy: bool,
    error: Option<String>,
    now: Rc<dyn Fn(&App) -> i64>,
    mds: Mds,
    /// Where it is, as last drawn.
    pub bounds: huntaway_widgets::popover::Measured,
}

impl CommentThread {
    pub fn new(
        guide: WeakEntity<GuideView>,
        client: Client,
        host: String,
        comment: GuideComment,
        can_ask: bool,
        now: Rc<dyn Fn(&App) -> i64>,
    ) -> Self {
        Self {
            guide,
            client,
            host,
            open: !comment.resolved,
            comment,
            can_ask,
            active: false,
            reply: None,
            busy: false,
            error: None,
            now,
            mds: Mds::default(),
            bounds: Default::default(),
        }
    }

    pub fn set(
        &mut self,
        comment: GuideComment,
        can_ask: bool,
        active: bool,
        cx: &mut Context<Self>,
    ) {
        if self.comment != comment || self.can_ask != can_ask || self.active != active {
            self.comment = comment;
            self.can_ask = can_ask;
            self.active = active;
            cx.notify();
        }
    }

    fn act(
        &mut self,
        method: &'static str,
        payload: serde_json::Value,
        then: impl FnOnce(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.busy = true;
        let run = super::mutate(&self.client, &self.host, method, payload);
        // Detached: it goes on with the guide left.
        cx.spawn(async move |this, cx| {
            let r = run.await;
            let _ = this.update(cx, |t, cx| {
                t.busy = false;
                match r {
                    Ok(_) => then(t),
                    Err(e) => {
                        t.error = Some(if e.is_empty() {
                            "That didn't work".into()
                        } else {
                            e
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| area("Say more, or ask again", "", window, cx));
        cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::Submit(Submit::SecondaryEnter) => this.send_reply(cx),
            InputEvent::Escape => {
                this.reply = None;
                cx.notify();
            }
            InputEvent::Changed => cx.notify(),
            _ => {}
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.reply = Some(input);
        cx.notify();
    }

    fn send_reply(&mut self, cx: &mut Context<Self>) {
        let Some(input) = &self.reply else { return };
        let text = input.read(cx).text();
        if text.trim().is_empty() || self.busy {
            return;
        }
        let id = self.comment.id.clone();
        self.act(
            "learning.reply",
            json!({ "id": id, "text": text }),
            |t| t.reply = None,
            cx,
        );
    }
}

impl Render for CommentThread {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = self.comment.clone();
        let waiting = awaits_answer(&c);
        let first = c
            .messages
            .first()
            .map(|m| m.text.clone())
            .unwrap_or_default();
        if c.resolved && !self.open {
            return div()
                .id(SharedString::from(format!("comment-{}", c.id)))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .px(px(8.))
                .py(px(4.))
                .text_px(12.)
                .line_height(huntaway_widgets::text::line(1.7))
                .text_color(theme::faint())
                .hover(|s| s.bg(white(0.03)).text_color(theme::muted()))
                .cursor_pointer()
                .on_click(cx.listener(|t, _, _, cx| {
                    t.open = true;
                    cx.notify();
                }))
                .child(icon(Icon::ChevronRight, 12., theme::faint()))
                .child(icon(Icon::Check, 12., tw::emerald_400()))
                .child(
                    div()
                        .flex_none()
                        .font_family(theme::MONO)
                        .child(huntaway_a11y::text(format!("C{}", c.number))),
                )
                .child(
                    div()
                        .truncate()
                        .child(huntaway_a11y::text(brief(&first, 100))),
                )
                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button))
                .into_any_element();
        }
        let now = (self.now)(cx);
        let id = c.id.clone();
        let status: AnyElement = if c.resolved {
            div()
                .text_color(tw::emerald_300())
                .child(huntaway_a11y::text("· resolved"))
                .into_any_element()
        } else if waiting {
            div()
                .child(huntaway_a11y::text("· waiting for the answer"))
                .into_any_element()
        } else {
            div()
                .child(huntaway_a11y::text("· answered"))
                .into_any_element()
        };
        let this = cx.entity().downgrade();
        let resolve_btn = if c.resolved {
            let (this, id) = (this.clone(), id.clone());
            icon_button(
                format!("reopen-{id}"),
                Icon::RotateCcw,
                12.,
                "Open it again",
                move |_, _, cx| {
                    let id = id.clone();
                    let _ = this.update(cx, |t, cx| {
                        t.act(
                            "learning.resolve",
                            json!({ "id": id, "resolved": false }),
                            |_| {},
                            cx,
                        )
                    });
                },
            )
        } else {
            let (this, id) = (this.clone(), id.clone());
            icon_button(
                format!("resolve-{id}"),
                Icon::Check,
                13.,
                "Resolve: fold it away",
                move |_, _, cx| {
                    let id = id.clone();
                    let _ = this.update(cx, |t, cx| {
                        t.act(
                            "learning.resolve",
                            json!({ "id": id, "resolved": true }),
                            |t| t.open = false,
                            cx,
                        )
                    });
                },
            )
        };
        let delete_btn = {
            let (this, id) = (this.clone(), id.clone());
            icon_button(
                format!("delete-{id}"),
                Icon::Trash2,
                12.,
                "Delete the question",
                move |_, _, cx| {
                    let id = id.clone();
                    let _ = this.update(cx, |t, cx| {
                        t.act("learning.removeComment", json!({ "id": id }), |_| {}, cx)
                    });
                },
            )
        };
        let mut messages = div().flex().flex_col().gap(px(10.));
        for (i, m) in c.messages.iter().enumerate() {
            messages = messages.child(match m.by {
                GuideMessageBy::User => div()
                    .text_px(13.)
                    .line_height(huntaway_widgets::text::line(1.7))
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(m.text.clone()))
                    .into_any_element(),
                GuideMessageBy::Agent => {
                    let md = self.mds.get(&format!("{}:{i}", c.id), &m.text, true, cx);
                    let ago = crate::model::parse_time(&m.at)
                        .map(|t| huntaway_widgets::time::time_ago(t, now))
                        .unwrap_or_default();
                    div()
                        .flex()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .bg(white(0.03))
                        .px(px(10.))
                        .py(px(8.))
                        .text_px(13.)
                        .child(div().mt(px(4.)).flex_none().child(icon(
                            Icon::CornerDownRight,
                            13.,
                            theme::accent(),
                        )))
                        .child(
                            div().min_w_0().flex_1().child(md).child(
                                div()
                                    .mt(px(4.))
                                    .text_px(11.)
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(format!("Answered {ago}"))),
                            ),
                        )
                        .a11y(
                            huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                                .attr("data-testid", "guide-answer"),
                        )
                        .into_any_element()
                }
            });
        }
        if waiting {
            messages = messages.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .child(icon(Icon::Loader2, 12., theme::muted()))
                    .child(huntaway_a11y::text("The subject's agent is answering…")),
            );
        }
        let reply: Option<AnyElement> = self.can_ask.then(|| match &self.reply {
            Some(input) => {
                let ready = !input.read(cx).text().trim().is_empty();
                let t1 = this.clone();
                let t2 = this.clone();
                div()
                    .mt(px(12.))
                    .child(writing_box(
                        input,
                        &format!("reply-{id}"),
                        "Reply",
                        self.busy,
                        None,
                        ready,
                        move |_, cx| {
                            let _ = t1.update(cx, |t, cx| t.send_reply(cx));
                        },
                        move |_, cx| {
                            let _ = t2.update(cx, |t, cx| {
                                t.reply = None;
                                cx.notify();
                            });
                        },
                    ))
                    .into_any_element()
            }
            None => div()
                .id(SharedString::from(format!("reply-{id}")))
                .mt(px(8.))
                .text_px(12.)
                .line_height(huntaway_widgets::text::line(1.7))
                .text_color(theme::faint())
                .hover(|s| s.text_color(theme::accent()))
                .cursor_pointer()
                .on_click(cx.listener(|t, _, window, cx| t.start_reply(window, cx)))
                .child(huntaway_a11y::text("Reply…"))
                .into_any_element(),
        });
        let guide = self.guide.clone();
        let cid = c.id.clone();
        div()
            .id(SharedString::from(format!("comment-{}", c.id)))
            .relative()
            .child(self.bounds.measure_bordered(1.))
            .rounded(px(8.))
            .border_1()
            .border_color(if self.active {
                alpha(theme::accent(), 0.6)
            } else {
                theme::line().into()
            })
            .bg(theme::panel())
            .p(px(12.))
            .line_height(huntaway_widgets::text::line(1.7))
            .on_hover(move |hovered, _, cx| {
                let id = hovered.then(|| cid.clone());
                let _ = guide.update(cx, |g, cx| g.set_active(id, cx));
            })
            .child(
                div()
                    .mb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_px(11.5)
                    .line_height(huntaway_widgets::text::line(1.7))
                    .text_color(theme::faint())
                    .child(icon(Icon::MessageCircleQuestion, 13., theme::accent()))
                    .child(
                        div()
                            .font_family(theme::MONO)
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text(format!("C{}", c.number))),
                    )
                    .child(status)
                    .child(
                        div()
                            .ml_auto()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(resolve_btn)
                            .child(delete_btn),
                    ),
            )
            .children(quote_el(
                &c.quote,
                place_of(c.anchor.file.as_ref(), c.anchor.start, c.anchor.end),
            ))
            .child(messages)
            .children(self.error.clone().map(|e| {
                div()
                    .mt(px(8.))
                    .text_px(12.)
                    .text_color(tw::red_400())
                    .child(huntaway_a11y::text(e))
            }))
            .children(reply)
            .a11y(
                huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                    .name(format!("Question C{}", c.number))
                    .attr("data-comment", c.id.clone()),
            )
            .into_any_element()
    }
}

//! How full a task's agent's context window is (task/Context.tsx): the header's pill, and the dialog it opens, like
//! Claude Code's `/context`. Drawn from the task's `context` on the board, as the React one is: the breakdown
//! (`tasks.context`'s `detail`) isn't drawn there either, so the dialog says there's none yet.
//!
//! Not as the React one: the autocompact buffer's stripes (a repeating gradient) are a flat fill.

use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, prelude::*, px, relative, rgb,
};
use huntaway_a11y::A11yExt as _;
use huntaway_protocol::domain::Context as TaskContext;
use huntaway_widgets::modal::Modal;
use huntaway_widgets::text::{TextStyles, text_width};
use huntaway_widgets::theme::{self, white};

use super::model::{self, Fill, Segment};

/// `#3987e5`, `white/7%`, and the buffer's stripes as one fill.
fn fill_color(f: Fill) -> Hsla {
    match f {
        Fill::Used => rgb(0x3987e5).into(),
        Fill::Free => white(0.07),
        Fill::Buffer => white(0.1),
    }
}

/// The pill (`ContextPill`): see the module. The task view sets the context it shows each frame.
pub struct ContextPill {
    pub ctx: Option<TaskContext>,
    open: bool,
    hover: Option<&'static str>,
}

impl ContextPill {
    pub fn new() -> Self {
        ContextPill {
            ctx: None,
            open: false,
            hover: None,
        }
    }

    /// Opens the dialog (for a page that shows it open).
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        cx.notify();
    }

    fn dialog(&self, ctx: &TaskContext, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let bar = model::segments(ctx);
        let max = ctx.max_tokens.filter(|m| *m != 0);
        let used = ctx.tokens;
        let hovered = bar.iter().find(|s| Some(s.id) == self.hover).cloned();
        let this = cx.entity().downgrade();
        let close = this.clone();

        let big = match max {
            Some(m) => model::percent(used, m),
            None => model::tokens(used),
        };
        let of = match max {
            Some(m) => format!("{} of {} tokens", model::tokens(used), model::tokens(m)),
            None => "tokens".into(),
        };
        let mut head = div()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .text_px(20.)
                    .line_height(px(30.))
                    .semibold()
                    .child(huntaway_a11y::text(big)),
            )
            // On the big number's baseline (`items-baseline`): its 30px line's baseline is 8.2px below this one's.
            .child(
                div()
                    .mt(px(8.))
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(of)),
            );
        if let Some(m) = &ctx.model {
            head = head.child(
                div()
                    .ml_auto()
                    .mt(px(9.))
                    .min_w_0()
                    .truncate()
                    .mono()
                    .text_px(11.)
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(m.clone())),
            );
        }
        let mut top = div().child(head);
        if let Some(m) = max {
            let mut strip = div()
                .mt(px(8.))
                .flex()
                .h(px(12.))
                .gap(px(2.))
                .overflow_hidden()
                .rounded(px(4.));
            for s in bar.iter().filter(|s| s.tokens > 0) {
                let dim = self.hover.is_some_and(|h| h != s.id);
                let id = s.id;
                let this = this.clone();
                strip = strip.child(
                    div()
                        .id(SharedString::from(format!("seg-{id}")))
                        .h_full()
                        .flex_shrink(1.)
                        .w(relative(s.tokens as f32 / m as f32))
                        .min_w(px(3.))
                        .bg(fill_color(s.fill))
                        .when(dim, |d| d.opacity(0.4))
                        .on_hover(move |on, _, cx| {
                            let _ = this.update(cx, |p, cx| {
                                p.hover = on.then_some(id);
                                cx.notify();
                            });
                        }),
                );
            }
            let line = div()
                .mt(px(4.))
                .h(px(16.))
                .text_px(11.5)
                .text_color(theme::muted())
                .when_some(hovered.clone(), |d, h| {
                    d.child(
                        div()
                            .flex()
                            .child(
                                div()
                                    .text_color(theme::fg())
                                    .child(huntaway_a11y::text(h.name)),
                            )
                            .child(huntaway_a11y::text(format!(
                                " · {} tokens · {}",
                                model::tokens(h.tokens),
                                model::percent(h.tokens, m)
                            ))),
                    )
                });
            top = top.child(strip).child(line);
        }
        top = top.child(
            div()
                .text_px(11.5)
                .text_color(theme::faint())
                .child(huntaway_a11y::text("No breakdown yet. Claude Code agents send one at the end of each turn; Codex and ACP agents only report the total.")),
        );
        let table = self.table(&bar, max, window, cx);
        Modal::new("context-dialog", "Context usage", move |_, cx| {
            let _ = close.update(cx, |p, cx| {
                p.open = false;
                p.hover = None;
                cx.notify();
            });
        })
        .max_width(576.)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .pr(px(4.))
                .text_px(12.5)
                .child(top)
                .child(table),
        )
        .into_any_element()
    }

    /// The rows: a swatch, the name, the tokens and the share, as an auto table lays them out (the room left over goes
    /// to the name and the tokens in proportion to how wide they are).
    fn table(
        &self,
        bar: &[Segment],
        max: Option<i64>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let w = |t: &str| f32::from(text_width(window, t, theme::SANS, 12.5, FontWeight::NORMAL));
        let names = bar.iter().map(|s| w(s.name)).fold(0., f32::max);
        let counts = bar
            .iter()
            .map(|s| w(&model::tokens(s.tokens)))
            .fold(0., f32::max);
        let mut rows = div().flex().flex_col().w_full();
        let this = cx.entity().downgrade();
        for s in bar {
            let id = s.id;
            let this = this.clone();
            let hovered = self.hover == Some(id);
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("ctx-row-{id}")))
                    .flex()
                    .items_center()
                    .w_full()
                    .when(hovered, |d| d.bg(white(0.05)))
                    .when_some(s.note, |d, n| d.tooltip(huntaway_widgets::tooltip::text(n)))
                    .on_hover(move |on, _, cx| {
                        let _ = this.update(cx, |p, cx| {
                            p.hover = on.then_some(id);
                            cx.notify();
                        });
                    })
                    .child(
                        div().flex_none().w(px(16.)).pl(px(4.)).py(px(2.)).child(
                            div()
                                .size(px(10.))
                                .rounded(px(4.))
                                .bg(fill_color(s.fill))
                                .when(s.fill == Fill::Free, |d| {
                                    d.border_1().border_color(white(0.15))
                                }),
                        ),
                    )
                    .child(
                        div()
                            .flex_grow(1.)
                            .flex_basis(px(names.max(1.)))
                            .py(px(2.))
                            .text_color(theme::fg())
                            .child(huntaway_a11y::text(s.name)),
                    )
                    .child(
                        div()
                            .flex_grow(1.)
                            .flex_basis(px(counts.max(1.)))
                            .flex()
                            .justify_end()
                            .py(px(2.))
                            .text_color(theme::muted())
                            .child(model::tokens(s.tokens)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(48.))
                            .flex()
                            .justify_end()
                            .pl(px(12.))
                            .pr(px(4.))
                            .py(px(2.))
                            .text_color(theme::faint())
                            .child(max.map(|m| model::percent(s.tokens, m)).unwrap_or_default()),
                    ),
            );
        }
        rows.into_any_element()
    }
}

impl Default for ContextPill {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for ContextPill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ctx) = self.ctx.clone() else {
            return div().into_any_element();
        };
        let full = model::nearly_full(&ctx);
        let fill = model::fill(&ctx);
        let ago = crate::settings::parts::time_ago(&ctx.updated_at);
        let this = cx.entity().downgrade();
        let dialog = self.open.then(|| self.dialog(&ctx, window, cx));
        let tone: Hsla = if full {
            super::st_attention()
        } else {
            theme::faint().into()
        };
        div()
            .child(
                div()
                    .id("context-pill")
                    .flex()
                    .flex_none()
                    .h(px(28.))
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme::line())
                    .px(px(8.))
                    .text_px(12.)
                    .text_color(theme::muted())
                    .hover(|s| s.bg(white(0.05)))
                    // Not over its own dialog (GPUI shows a title after a moment, where the pointer still is).
                    .when(!self.open, |d| {
                        d.tooltip(huntaway_widgets::tooltip::text(model::summary_title(
                            &ctx, &ago,
                        )))
                    })
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |p, cx| p.open(cx));
                    })
                    .child(huntaway_a11y::text("Context"))
                    .when_some(fill, |d, f| {
                        d.child(
                            div()
                                .flex_none()
                                .h(px(4.))
                                .w(px(32.))
                                .overflow_hidden()
                                .rounded_full()
                                .bg(white(0.07))
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(f as f32 / 100.))
                                        .rounded_full()
                                        .bg(if full {
                                            super::st_attention()
                                        } else {
                                            theme::accent().into()
                                        }),
                                ),
                        )
                    })
                    .child(
                        div()
                            .text_color(tone)
                            .child(huntaway_a11y::text(model::pill_text(&ctx))),
                    )
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                            .key("context-pill")
                            .title(model::summary_title(&ctx, &ago)),
                    ),
            )
            .children(dialog)
            .into_any_element()
    }
}

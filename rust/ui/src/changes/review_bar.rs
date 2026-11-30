//! The comments for the agent that haven't been sent (git/ReviewBar.tsx): how many, a list of them (each one goes to
//! its lines), and a button that sends them all as one message, as the thread's composer would (queued while the
//! agent works, where it doesn't take messages as it runs).

use gpui::{
    AnyElement, Context, IntoElement, MouseButton, ParentElement, SharedString, Styled, Window,
    div, prelude::*, px,
};
use huntaway_widgets::controls::Button;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::{Icon, icon};

use super::ChangesView;
use super::comments::line_range;
use crate::code::state::set_changes_place;

impl ChangesView {
    pub(super) fn review_bar(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let r = &self.review;
        if r.comments.is_empty() && r.drafts.is_empty() {
            return None;
        }
        let this = cx.entity().downgrade();
        let queue = self.facts.running && (!self.facts.steerable || self.facts.queued);
        let unfinished: Vec<_> = r
            .drafts
            .iter()
            .filter(|d| d.of.is_none())
            .cloned()
            .collect();
        let mut rows = Vec::new();
        if self.review_open {
            let entries = r
                .comments
                .iter()
                .map(|c| {
                    (
                        c.clone(),
                        c.id.clone(),
                        r.drafts.iter().any(|d| d.of.as_ref() == Some(&c.id)),
                    )
                })
                .chain(unfinished.iter().map(|d| (d.clone(), d.id.clone(), true)));
            for (c, anchor, draft) in entries {
                let (w, w2) = (this.clone(), this.clone());
                let (path, cid) = (c.lines.path.clone(), c.id.clone());
                let is_draft = r.drafts.iter().any(|d| d.id == c.id);
                let group = SharedString::from(format!("review-row-{anchor}"));
                let jump_to = anchor.clone();
                rows.push(
                    div()
                        .id(SharedString::from(format!("review:{anchor}")))
                        .group(group.clone())
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(2.))
                        .hover(|s| s.bg(white(0.04)))
                        .child(
                            div()
                                .id(SharedString::from(format!("jump:{anchor}")))
                                .flex()
                                .min_w_0()
                                .flex_1()
                                .items_baseline()
                                .gap(px(8.))
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .on_click(move |_, window, cx| {
                                    let (p, j) = (path.clone(), jump_to.clone());
                                    w.update(cx, |v, cx| {
                                        // To its file's diff, and scrolled to once it's drawn.
                                        let known = v
                                            .parsed
                                            .as_ref()
                                            .is_some_and(|x| x.files.iter().any(|f| f.path == p));
                                        let key = v.key.clone();
                                        set_changes_place(&key, cx, |pl| {
                                            pl.at = known.then_some(p)
                                        });
                                        v.tree_shown = false;
                                        v.jump = Some(j);
                                        window.focus(&v.focus, cx);
                                        cx.notify();
                                    })
                                    .ok();
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .mono()
                                        .text_px(11.5)
                                        .text_color(theme::muted())
                                        .child(huntaway_a11y::text(format!(
                                            "{}, {}",
                                            c.lines.path,
                                            line_range(&c.lines)
                                        ))),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_px(11.)
                                        .text_color(theme::faint())
                                        .child(huntaway_a11y::text(c.lines.source.clone())),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(if draft {
                                            tw::amber_300()
                                        } else {
                                            theme::fg()
                                        })
                                        .child(huntaway_a11y::text(if draft {
                                            if c.note.trim().is_empty() {
                                                "(being written)".to_string()
                                            } else {
                                                format!("{} (being written)", c.note)
                                            }
                                        } else {
                                            c.note.clone()
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("del:{anchor}")))
                                .flex_none()
                                .self_center()
                                .opacity(0.)
                                .group_hover(group, |s| s.opacity(1.))
                                .hover(|s| s.text_color(tw::red_300()))
                                .tooltip(huntaway_widgets::tooltip::text("Delete the comment"))
                                .on_click(move |_, _, cx| {
                                    let cid = cid.clone();
                                    w2.update(cx, |v, cx| {
                                        // One being written may be where it can't be seen any more: it goes from here.
                                        v.edit_review(cx, |r| {
                                            if is_draft {
                                                r.drop_draft(&cid)
                                            } else {
                                                r.remove_comments(std::slice::from_ref(&cid))
                                            }
                                        })
                                    })
                                    .ok();
                                })
                                .child(icon(Icon::X, 12., theme::faint())),
                        ),
                );
            }
        }
        let n = r.comments.len();
        let (w_toggle, w_discard, w_send) = (this.clone(), this.clone(), this.clone());
        let open = self.review_open;
        Some(
            div()
                .flex_none()
                .border_t_1()
                .border_color(theme::line())
                .font_family(theme::SANS)
                .text_px(12.)
                .line_height(px(18.))
                .when(open, |d| {
                    d.child(
                        div()
                            .id("review-list")
                            .max_h(px(192.))
                            .overflow_y_scroll()
                            .border_b_1()
                            .border_color(theme::line())
                            .py(px(4.))
                            .children(rows),
                    )
                })
                .child(
                    div()
                        .flex()
                        .h(px(32.))
                        .items_center()
                        .gap(px(8.))
                        .px(px(8.))
                        .child(
                            div()
                                .id("review-toggle")
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .text_color(theme::muted())
                                .hover(|s| s.text_color(theme::fg()))
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .on_click(move |_, _, cx| {
                                    w_toggle
                                        .update(cx, |v, cx| {
                                            v.review_open = !v.review_open;
                                            cx.notify();
                                        })
                                        .ok();
                                })
                                .child(icon(
                                    if open {
                                        Icon::ChevronDown
                                    } else {
                                        Icon::ChevronRight
                                    },
                                    12.,
                                    theme::muted(),
                                ))
                                .child(icon(Icon::MessageSquare, 12., theme::accent()))
                                .child(huntaway_a11y::text(if n > 0 {
                                    format!(
                                        "{n} comment{} for the agent",
                                        if n == 1 { "" } else { "s" }
                                    )
                                } else {
                                    "No comments added yet".into()
                                }))
                                .when(!unfinished.is_empty(), |d| {
                                    d.child(div().text_color(tw::amber_300()).child(
                                        huntaway_a11y::text(format!(
                                            "· {} being written",
                                            unfinished.len()
                                        )),
                                    ))
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_px(11.)
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(
                                    "also in the thread's composer, to send with a message",
                                )),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    Button::new("review-discard")
                                        .small()
                                        .label("Discard")
                                        .on_click(move |_, _, cx| {
                                            w_discard.update(cx, |v, cx| v.discard_review(cx)).ok();
                                        }),
                                )
                                .child(
                                    Button::new("review-send")
                                        .small()
                                        .primary()
                                        .disabled(n == 0 || self.sending)
                                        .title(if queue {
                                            "Queued: the agent gets them when it finishes"
                                        } else {
                                            "Sends them to the agent as one message"
                                        })
                                        .when(self.sending, |b| b.icon(Icon::Loader2, 12.))
                                        .label(if queue {
                                            "Queue for the agent"
                                        } else {
                                            "Send to the agent"
                                        })
                                        .on_click(move |_, _, cx| {
                                            w_send.update(cx, |v, cx| v.send_review(cx)).ok();
                                        }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

//! The composer's parts as the React ones draw them: the rows of messages in flight, the `/` menu and its hint, the
//! mentions, the files attached, the permission mode's menu, the model and effort pickers, and dictation's button and
//! pill.

use std::sync::Arc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Div, FontWeight, Image, InteractiveElement,
    IntoElement, ObjectFit, ParentElement, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledImage, Window, deferred, div, img, prelude::*, px,
};
use huntaway_a11y::A11yExt as _;
use huntaway_client::storage::AttachmentRef;
use huntaway_protocol::domain::{Steer, Task};
use huntaway_widgets::popover::float;
use huntaway_widgets::select::{Select, SelectOption};
use huntaway_widgets::status::icon_path;
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::tooltip;
use huntaway_widgets::{Icon, icon};
use serde_json::json;

use super::draft::{self, Draft};
use super::model::{self, ModeControl, RefItem, SkillItem};
use super::{Composer, Phase};
use crate::changes::comments::{Comment, line_range};
use crate::task::model::{project_of, task_config, widget_status};

/// `mb-2 text-xs text-red-400`.
pub fn error_line(e: String) -> impl IntoElement {
    div()
        .mb(px(8.))
        .text_tw_xs()
        .text_color(tw::red_400())
        .child(huntaway_a11y::text(e))
}

/// A square button of `round` px with a faint icon (`rounded-md text-faint hover:bg-white/5 hover:text-fg`).
pub fn plain_button(id: &'static str, i: Icon, size: f32, round: f32) -> Stateful<Div> {
    let group = SharedString::from(format!("{id}-group"));
    div()
        .id(id)
        .group(group.clone())
        .flex()
        .items_center()
        .justify_center()
        .size(px(round))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(white(0.05)))
        .child(icon(i, size, theme::faint()).group_hover(group, |s| s.text_color(theme::fg())))
}

/// A round button: the accent's (Send) or `bg-white/10` (Queue, Stop); `disabled:bg-white/10`.
pub fn round_button(
    id: &'static str,
    round: f32,
    accent: bool,
    disabled: bool,
    title: impl Into<gpui::SharedString>,
) -> Stateful<Div> {
    let b = div()
        .id(id)
        .child(huntaway_a11y::open(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                .title(title)
                .disabled(disabled),
        ))
        .flex()
        .items_center()
        .justify_center()
        .size(px(round))
        .rounded_full();
    match (accent, disabled) {
        (_, true) => b.bg(white(0.1)),
        (true, false) => b
            .bg(theme::accent_strong())
            .cursor_pointer()
            .hover(|s| s.bg(theme::accent())),
        (false, false) => b
            .bg(white(0.1))
            .cursor_pointer()
            .hover(|s| s.bg(white(0.15))),
    }
}

/// A message's text and files (`QueuedMessage`): the text clamped to four lines.
fn queued_message(c: &Composer, text: &str, cx: &App) -> Div {
    let (body, files) = model::split_attachments(text);
    div()
        .when(!body.is_empty(), |d| {
            d.child(
                div()
                    .text_px(13.)
                    .text_color(theme::muted())
                    .line_clamp(4)
                    .child(body),
            )
        })
        .when(!files.is_empty(), |d| {
            d.child(
                div()
                    .mt(px(4.))
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(files.iter().map(|f| thumb(c, f, cx))),
            )
        })
}

/// A row of a message in flight: `flex items-start gap-2 border-b border-line py-2 pr-2 pl-4`.
fn flight_row(lead: AnyElement) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme::line())
        .py(px(8.))
        .pr(px(8.))
        .pl(px(16.))
        .child(div().mt(px(4.)).flex_none().child(lead))
}

fn note(text: String) -> Div {
    div()
        .mt(px(2.))
        .text_px(11.)
        .text_color(theme::faint())
        .child(huntaway_a11y::text(text))
}

/// A message steering the running agent, which reads it once it finishes its current step.
pub fn steer_row(c: &Composer, s: &Steer, cx: &App) -> Div {
    flight_row(huntaway_widgets::loading::spinner(12., theme::faint())).child(
        div()
            .min_w_0()
            .flex_1()
            .child(queued_message(c, &s.text, cx))
            .child(note(format!(
                "{}the agent reads it once it finishes its current step",
                if s.from_agent {
                    "From another agent: "
                } else {
                    "Sent: "
                }
            ))),
    )
}

/// The message queued for the agent's next turn, with "Unqueue and edit".
pub fn queued_row(
    c: &Composer,
    q: &str,
    when: &'static str,
    on_unqueue: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    flight_row(icon(Icon::Clock, 12., theme::faint()).into_any_element())
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(queued_message(c, q, cx))
                .child(note(when.into())),
        )
        .child(
            div()
                .id("composer-unqueue")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(white(0.05)))
                .tooltip(tooltip::text("Unqueue and edit"))
                .child(icon(Icon::X, 13., theme::faint()))
                .on_click(on_unqueue),
        )
}

/// The diff's comments waiting to go with the next message (`ComposerComments`): each one's file and lines, and its
/// note.
pub fn comments(comments: &[Comment], cx: &mut Context<Composer>) -> impl IntoElement + use<> {
    let n = comments.len();
    let chips = comments.iter().enumerate().map(|(i, c)| {
        let l = &c.lines;
        let file = l.path.rsplit('/').next().unwrap_or(&l.path).to_string();
        let lines = if l.start == l.end {
            l.start.to_string()
        } else {
            format!("{}–{}", l.start, l.end)
        };
        let id = c.id.clone();
        div()
            .id(("comment", i))
            .flex()
            .max_w_full()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::raised())
            .py(px(2.))
            .pr(px(2.))
            .pl(px(8.))
            .text_px(11.5)
            .tooltip(tooltip::text(format!(
                "{}, {} ({})\n\n{}",
                l.path,
                line_range(l),
                l.source,
                c.note
            )))
            .child(
                div()
                    .flex_none()
                    .mono()
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(format!("{file}:{lines}"))),
            )
            .child(
                div()
                    .max_w(px(28. * 11.5 * 0.55))
                    .min_w_0()
                    .truncate()
                    .text_color(theme::fg())
                    .child(huntaway_a11y::text(c.note.clone())),
            )
            .child(
                div()
                    .id(("remove-comment", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(white(0.1)))
                    .tooltip(tooltip::text("Remove the comment"))
                    .child(icon(Icon::X, 11., theme::faint()))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.remove_comment(id.clone(), cx)),
                    )
                    .a11y(
                        huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                            .title("Remove the comment")
                            .name("Remove the comment"),
                    ),
            )
    });
    div()
        .border_b_1()
        .border_color(theme::line())
        .px(px(16.))
        .py(px(8.))
        .child(
            div()
                .mb(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_px(11.)
                .text_color(theme::faint())
                .child(icon(Icon::MessageSquare, 11., theme::accent()))
                .child(huntaway_a11y::text(format!(
                    "{} on the diff, sent with this message",
                    if n == 1 {
                        "A comment".to_string()
                    } else {
                        format!("{n} comments")
                    }
                ))),
        )
        .child(div().flex().flex_wrap().gap(px(6.)).children(chips))
}

/// The `/` menu: `max-h-60 overflow-y-auto border-b border-line py-1`, a row per item.
pub fn skill_menu(
    items: &[SkillItem],
    selected: usize,
    loading: bool,
    styles: bool,
    scroll: &ScrollHandle,
    window: &Window,
    cx: &mut Context<Composer>,
) -> impl IntoElement + use<> {
    let rows = items.iter().enumerate().map(|(n, i)| {
        let item = i.clone();
        let lit = n == selected;
        // Rows of 26.75 (`py-1` round a line of 18.75), each edge on Chromium's pixel, so they don't drift.
        let edge = |k: usize| (k as f32 * 26.75 + 0.001).round();
        div()
            .id(("skill", n))
            .h(px(edge(n + 1) - edge(n)))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(4.))
            .text_px(12.5)
            .cursor_pointer()
            // `data-selected`, which index.css also outlines for the board's lasso (2px of the accent, inside).
            .when(lit, |d| {
                d.bg(white(0.05))
                    .border_2()
                    .border_color(theme::accent())
                    .px(px(14.))
                    .py(px(2.))
            })
            .child(icon(
                if i.style.is_some() {
                    Icon::Palette
                } else if i.builtin {
                    Icon::Layers
                } else {
                    Icon::Sparkles
                },
                12.,
                theme::faint(),
            ))
            // Its width as Chromium has it, so the description after it starts where the React one does.
            .child(
                sized_text(
                    window,
                    if i.style.is_some() {
                        i.name.clone()
                    } else {
                        format!("{}{}", i.prefix, i.name)
                    },
                    theme::MONO,
                    12.5,
                    FontWeight::NORMAL,
                )
                .mono()
                .text_color(theme::fg()),
            )
            .when(i.style == Some(true), |d| {
                d.child(
                    div()
                        .flex_none()
                        .rounded(px(4.))
                        .bg(white(0.1))
                        .px(px(4.))
                        .text_px(10.5)
                        .text_color(theme::muted())
                        .child(huntaway_a11y::text("current")),
                )
            })
            .when(!i.description.is_empty(), |d| {
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::faint())
                        .child(huntaway_a11y::text(i.description.clone())),
                )
                .tooltip(tooltip::text(i.description.clone()))
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.skills.selected != n {
                    this.skills.selected = n;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    window.prevent_default();
                    this.pick_skill(&item, window, cx);
                }),
            )
            .a11y({
                let name = if i.style.is_some() {
                    i.name.to_string()
                } else {
                    format!("{}{}", i.prefix, i.name)
                };
                let mut node = huntaway_a11y::Node::new(huntaway_a11y::Role::Option)
                    .name(if i.description.is_empty() {
                        name
                    } else {
                        format!("{name} {}", i.description)
                    })
                    .selected(lit)
                    .key(format!("{}{}", i.prefix, i.name));
                if lit {
                    node = node.attr("data-selected", "true");
                }
                if !i.description.is_empty() {
                    node = node.title(i.description.clone());
                }
                node
            })
    });
    div()
        .id("skill-menu")
        .flex()
        .flex_col()
        .max_h(px(240.))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .border_b_1()
        .border_color(theme::line())
        .py(px(4.))
        .children(rows)
        .when(loading, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(4.))
                    .text_px(12.)
                    .text_color(theme::faint())
                    .child(huntaway_widgets::loading::spinner(12., theme::faint()))
                    .child(huntaway_a11y::text(if styles {
                        "Loading output styles…"
                    } else {
                        "Loading skills…"
                    })),
            )
        })
        .a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::ListBox)
                .name(if items.iter().any(|i| i.style.is_some()) {
                    "Output styles"
                } else {
                    "Skills"
                })
                .key("skills"),
        )
}

/// What the command the message starts with does (`SkillHint`).
pub fn skill_hint(i: &SkillItem) -> impl IntoElement {
    let description = if !i.description.is_empty() {
        i.description.clone()
    } else if i.prefix == '$' {
        "Ask the agent to use this skill".into()
    } else {
        "Run this skill".into()
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme::line())
        .px(px(16.))
        .py(px(6.))
        .text_px(12.)
        .text_color(theme::faint())
        .child(icon(
            if i.builtin {
                Icon::Layers
            } else {
                Icon::Sparkles
            },
            12.,
            theme::faint(),
        ))
        .child(
            div()
                .flex_none()
                .mono()
                .text_color(theme::muted())
                .child(huntaway_a11y::text(format!(
                    "{}{} {}",
                    i.prefix,
                    i.name,
                    i.args.unwrap_or("[arguments]")
                ))),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(huntaway_a11y::text(description)),
        )
}

/// The projects and tasks the text names, each once (`RefChips`): `px-4 pt-1 pb-2`.
pub fn mentions(items: &[RefItem]) -> impl IntoElement {
    div()
        .px(px(16.))
        .pt(px(4.))
        .pb(px(8.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .text_px(12.)
        .text_color(theme::faint())
        .child(div().mr(px(2.)).child(huntaway_a11y::text("Mentions")))
        .children(items.iter().enumerate().map(|(n, m)| {
            let lead = match m.status {
                Some(st) => {
                    let w = widget_status(st);
                    huntaway_widgets::asset_icon(icon_path(w, 12), 12., theme::status(w))
                }
                None => icon(Icon::FolderGit2, 12., theme::accent()),
            };
            div()
                .id(("mention", n))
                .flex()
                .h(px(24.))
                .max_w(px(256.))
                .items_center()
                .gap(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(theme::line())
                .bg(theme::panel_2())
                .px(px(6.))
                .text_color(theme::fg())
                .tooltip(tooltip::text(model::mention_title(m)))
                .child(lead)
                .child(
                    div()
                        .flex_none()
                        .mono()
                        .text_px(11.5)
                        .text_color(theme::accent())
                        .child(huntaway_a11y::text(m.value.clone())),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(huntaway_a11y::text(m.title.clone())),
                )
        }))
}

/// A file's chip (`Chip`): its name, or a spinner while it uploads.
fn chip(name: &str, pending: bool) -> Div {
    div()
        .flex()
        .h(px(32.))
        .max_w(px(220.))
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .px(px(8.))
        .text_px(12.)
        .text_color(theme::muted())
        .child(if pending {
            huntaway_widgets::loading::spinner(13., theme::muted())
        } else {
            icon(Icon::FileText, 13., theme::muted()).into_any_element()
        })
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(huntaway_a11y::text(name.to_string())),
        )
}

/// A picture's thumbnail, which opens it full size; another file's chip (`Thumb`).
fn thumb(c: &Composer, f: &AttachmentRef, _cx: &App) -> AnyElement {
    if !model::is_image(&f.name) {
        return chip(&f.name, false).into_any_element();
    }
    let image = draft::image(&c.host, &f.id);
    let shown = div()
        .id(SharedString::from(format!("thumb-{}", f.id)))
        .flex()
        .items_center()
        .justify_center()
        .size(px(64.))
        .overflow_hidden()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::panel())
        .hover(|s| s.border_color(theme::line_strong()))
        .tooltip(tooltip::text(f.name.clone()));
    match image {
        Some(i) => {
            let (name, open) = (SharedString::from(f.name.clone()), i.clone());
            let this = c.me.clone();
            shown
                .child(img(i).size_full().object_fit(ObjectFit::Cover))
                .on_click(move |_, _, cx| {
                    let (name, open) = (name.clone(), open.clone());
                    let _ = this.update(cx, |c, cx| {
                        c.lightbox = Some((name, open));
                        cx.notify();
                    });
                })
                .into_any_element()
        }
        None => shown
            .child(huntaway_widgets::loading::spinner(13., theme::faint()))
            .into_any_element(),
    }
}

/// The files attached so far, each removable (`DraftAttachments`): `px-4 pt-1 pb-2`.
pub fn draft_attachments(c: &Composer, d: &Draft, cx: &App) -> impl IntoElement {
    let uploaded = d
        .files
        .iter()
        .map(|f| (f.id.clone(), f.name.clone(), thumb(c, f, cx)));
    let pending = d.pending.iter().map(|p| {
        (
            p.key.to_string(),
            p.name.clone(),
            chip(&p.name, true).into_any_element(),
        )
    });
    let items: Vec<_> = uploaded.chain(pending).collect();
    div()
        .px(px(16.))
        .pt(px(4.))
        .pb(px(8.))
        .when(!items.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(items.into_iter().map(|(id, name, shown)| {
                        let group = SharedString::from(format!("file-{id}"));
                        let draft = c.draft.clone();
                        div().group(group.clone()).relative().child(shown).child(
                            div()
                                .id(SharedString::from(format!("remove-{id}")))
                                .absolute()
                                .top(px(-6.))
                                .right(px(-6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(18.))
                                .rounded_full()
                                .border_1()
                                .border_color(theme::line_strong())
                                .bg(theme::panel_2())
                                // Shown on hover; always on a touch screen (`touch:opacity-100`).
                                .when(!huntaway_widgets::touch(), |d| {
                                    d.invisible().group_hover(group, |s| s.visible())
                                })
                                .tooltip(tooltip::text(format!("Remove {name}")))
                                .child(icon(Icon::X, 10., theme::muted()))
                                .on_click(move |_, _, cx| {
                                    draft.update(cx, |d, cx| d.remove(&id, cx));
                                }),
                        )
                    })),
            )
        })
        .when_some(d.attach_err.clone(), |el, e| {
            el.child(
                div()
                    .mt(px(4.))
                    .text_tw_xs()
                    .text_color(tw::red_400())
                    .child(e),
            )
        })
}

/// A picture at full size over everything else (`Lightbox`); a press anywhere closes it.
pub fn lightbox(
    name: SharedString,
    image: Arc<Image>,
    on_close: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    deferred(
        div()
            .id("lightbox")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .p(px(24.))
            .bg(theme::black(0.8))
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, on_close)
            .child(
                img(image)
                    .max_w(gpui::relative(0.9))
                    .max_h(gpui::relative(0.9))
                    .rounded(px(6.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(
                div()
                    .text_px(12.)
                    .text_color(theme::muted())
                    .child(huntaway_a11y::text(name)),
            ),
    )
    .priority(3)
}

/// The permission mode's button and, open, its menu over it (`ModeSelect`).
pub fn mode_select(
    c: &mut Composer,
    control: &ModeControl,
    running: bool,
    window: &mut Window,
    cx: &mut Context<Composer>,
) -> AnyElement {
    let info = model::mode_info(control.mode);
    let (i, color) = model::mode_style(control.mode);
    let button = div()
        .id("mode-select")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .px(px(6.))
        .text_px(11.5)
        .text_color(color)
        .cursor_pointer()
        .hover(|s| s.border_color(theme::line_strong()).bg(white(0.05)))
        .track_focus(&c.mode_focus)
        // Not over its open menu (a headless browser never shows a `title`).
        .when(!c.mode_open, |d| {
            d.tooltip(tooltip::text(format!(
                "Permission mode: {} (Shift+Tab in the message box to cycle; Escape, Shift+Tab to leave the box)",
                info.description
            )))
        })
        .child(c.mode_button.measure_bordered(1.))
        .child(icon(i, 12., color))
        .child(sized_text(window, info.label, theme::SANS, 11.5, FontWeight::NORMAL))
        .child(icon(Icon::ChevronDown, 11., theme::faint()))
        // Escape closes its menu, and only that (not a subagent's thread, nor the task).
        .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
            if e.keystroke.key == "escape" && this.mode_open {
                this.mode_open = false;
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .on_click(cx.listener(|this, _, window, cx| {
            window.focus(&this.mode_focus, cx);
            this.mode_open = !this.mode_open;
            cx.notify();
        }))
        .a11y(
            huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title(format!(
                "Permission mode: {} (Shift+Tab in the message box to cycle; Escape, Shift+Tab to leave the box)",
                info.description
            )),
        );
    let menu = c
        .mode_button
        .get()
        .filter(|_| c.mode_open)
        .map(|target| {
            let current = control.mode;
            let inherited = model::mode_info(control.inherited).label;
            let rows = model::MODES.iter().map(|m| {
                let (i, color) = model::mode_style(m.mode);
                let mode = m.mode;
                div()
                    .id(SharedString::from(format!("mode-{}", m.id)))
                    .flex()
                    .w_full()
                    .items_start()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .px(px(8.))
                    .py(px(6.))
                    .cursor_pointer()
                    .when(m.mode == current, |d| d.bg(white(0.04)))
                    .hover(|s| s.bg(white(0.05)))
                    .child(div().mt(px(2.)).child(icon(i, 12., color)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_px(12.5)
                                    .line_height(px(18.75))
                                    .text_color(theme::fg())
                                    .child(huntaway_a11y::text(m.label)),
                            )
                            .child(
                                div()
                                    .text_px(11.5)
                                    .line_height(px(17.25))
                                    .text_color(theme::faint())
                                    .child(huntaway_a11y::text(m.description)),
                            ),
                    )
                    .when(m.mode == current, |d| {
                        d.child(div().mt(px(2.)).child(icon(Icon::Check, 13., theme::accent())))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_mode(Some(mode), cx)))
                    .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button))
            });
            let overridden = control.overridden;
            let reset = div()
                .id("mode-reset")
                .mt(px(4.))
                .flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .border_t_1()
                .border_color(theme::line())
                .px(px(8.))
                .py(px(6.))
                .text_px(11.5)
                .text_color(if overridden { theme::muted() } else { theme::faint() })
                .child(huntaway_a11y::text(if overridden {
                    format!("Reset to {} ({inherited})", control.source)
                } else {
                    format!("Using {} ({inherited})", control.source)
                }))
                .when(overridden, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(white(0.05)))
                        .on_click(cx.listener(|this, _, _, cx| this.set_mode(None, cx)))
                });
            let panel = div()
                .id("mode-menu")
                .w(px(320.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line_strong())
                .bg(theme::panel_2())
                .p(px(4.))
                .shadow(theme::shadow_xl(0.25))
                .occlude()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.mode_open = false;
                    cx.notify();
                }))
                .children(rows)
                .child(reset)
                .when(running, |d| {
                    d.child(
                        div()
                            .px(px(8.))
                            .pt(px(4.))
                            .pb(px(2.))
                            .text_px(11.)
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("Changes apply from the next message. Bypass and Don't ask also settle prompts in the current run.")),
                    )
                })
                // `absolute bottom-full … shadow-xl`, as a check finds the open menu.
                .a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Generic)
                        .attr("class", "absolute bottom-full left-0 z-20 mb-1.5 w-80 rounded-lg shadow-xl"),
                );
            float(target, Anchor::TopLeft, Anchor::BottomLeft, (0., -6.), 8., 2, panel)
        });
    div()
        .flex_none()
        .child(button)
        .children(menu)
        .into_any_element()
}

/// `pickerClass`: `h-6 min-w-0 max-w-40 shrink rounded-md border border-line px-1 text-[11.5px] text-muted`.
fn picker<S: Styled>(s: S) -> S {
    s.h(px(24.))
        .min_w_0()
        .max_w(px(160.))
        .flex_shrink_1()
        .rounded(px(6.))
        .border_1()
        .border_color(theme::line())
        .px(px(4.))
        .text_px(11.5)
        .text_color(theme::muted())
}

/// A picker as wide as Chromium makes a select of `options`: its widest label (unrounded), the gap and chevron, its
/// padding and border.
fn select_width(window: &Window, options: &[SelectOption]) -> f32 {
    let widest = options
        .iter()
        .map(|o| {
            f32::from(huntaway_widgets::text::text_width(
                window,
                &o.label,
                theme::SANS,
                11.5,
                FontWeight::NORMAL,
            ))
        })
        .fold(0., f32::max);
    (widest + 4. + 13. + 8. + 2.).min(160.)
}

/// The model the thread inherits, as its agent sees it (`inheritedModel` for a Claude config).
fn inherited_model(c: &Composer, task: &Task) -> Option<String> {
    let board = c.board.borrow();
    let project = project_of(&board, &c.host, task).and_then(|p| p.model.clone());
    let profile = board
        .profiles
        .iter()
        .find(|p| *p.host_id == *c.host && p.id == task.profile_id)
        .and_then(|p| p.default_model.clone());
    let host = board
        .host_settings
        .get(&c.host)
        .and_then(|s| s.default_model.clone());
    [project, profile, host]
        .into_iter()
        .flatten()
        .find(|m| !m.trim().is_empty())
        .or_else(|| {
            task.model
                .is_none()
                .then(|| task.context.as_ref().and_then(|x| x.model.clone()))
                .flatten()
        })
}

/// The thread's model and effort, beside the mode: what its next run starts with (`ModelEffort`).
pub fn model_effort(
    c: &mut Composer,
    task: &Task,
    window: &mut Window,
    _cx: &mut Context<Composer>,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let board = c.board.borrow().clone();
    let agent = task_config(&board, &c.host, task).map(|cfg| {
        serde_json::to_value(cfg.agent)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    });
    let listed = matches!(agent.as_deref(), Some("codex" | "acp"));
    let value = task.model.clone().unwrap_or_default();
    if let Some(field) = c.custom_model.clone() {
        out.push(
            div()
                .w(px(208.))
                .flex_none()
                .child(field)
                .into_any_element(),
        );
    } else {
        let default = match inherited_model(c, task) {
            Some(m) => format!("Default model ({m})"),
            None => "Default model".into(),
        };
        let mut options = vec![SelectOption::new("", default)];
        if !listed {
            for m in ["fable", "opus", "sonnet", "haiku"] {
                let mut l = m.to_string();
                l[..1].make_ascii_uppercase();
                options.push(SelectOption::new(m, l));
            }
        }
        if !value.is_empty() && !options.iter().any(|o| o.value == value.as_str()) {
            options.push(SelectOption::new(value.clone(), value.clone()));
        }
        options.push(SelectOption::new("__custom", "Specific model…"));
        let this = c.me.clone();
        let w = select_width(window, &options);
        out.push(
            picker(
                Select::new("composer-model", value.clone(), options)
                    .w(px(w))
                    .aria_label("Model")
                    .title("Model")
                    .on_change(move |v, window, cx| {
                        let v = v.to_string();
                        let _ = this.update(cx, |c, cx| {
                            if v == "__custom" {
                                c.edit_model(window, cx);
                            } else {
                                let m = (!v.is_empty()).then_some(v);
                                c.update_task(json!({ "model": m }), Some("model"), cx);
                            }
                        });
                    }),
            )
            .into_any_element(),
        );
    }
    if let Some(Some(f)) = &task.model_fallback {
        let to = huntaway_protocol::domain::thread_permission::model_name(&f.to);
        out.push(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .text_px(11.5)
                .text_color(tw::amber_300())
                .child(icon(Icon::ShieldAlert, 11., tw::amber_300()))
                .child(huntaway_a11y::text(to))
                .into_any_element(),
        );
    }
    let host_effort = board.host_settings.get(&c.host).and_then(|s| {
        s.default_effort
            .as_ref()
            .and_then(|e| serde_json::to_value(e).ok())
            .and_then(|v| v.as_str().map(str::to_owned))
    });
    let effort = task
        .effort
        .and_then(|e| serde_json::to_value(e).ok())
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let mut options = vec![SelectOption::new(
        "",
        match &host_effort {
            Some(e) => format!("Default effort ({e})"),
            None => "Default effort".into(),
        },
    )];
    let mut efforts: Vec<String> = ["low", "medium", "high", "xhigh", "max"]
        .map(String::from)
        .to_vec();
    if !effort.is_empty() && !efforts.contains(&effort) {
        efforts.push(effort.clone());
    }
    for e in efforts {
        options.push(SelectOption::new(e.clone(), format!("{e} effort")));
    }
    let this = c.me.clone();
    let w = select_width(window, &options);
    out.push(
        picker(
            Select::new("composer-effort", effort, options)
                .w(px(w))
                .aria_label("Effort")
                .title("Effort")
                .on_change(move |v, _, cx| {
                    let e = (!v.is_empty()).then(|| v.to_string());
                    let _ = this.update(cx, |c, cx| {
                        c.update_task(json!({ "effort": e }), Some("effort"), cx)
                    });
                }),
        )
        .into_any_element(),
    );
    if let Some(e) = &c.change_err {
        out.push(
            div()
                .id("change-err")
                .min_w_0()
                .truncate()
                .text_px(11.)
                .text_color(tw::red_400())
                .tooltip(tooltip::text(e.clone()))
                .child(huntaway_a11y::text(e.clone()))
                .into_any_element(),
        );
    }
    out
}

/// The microphone's button, or while it records, the pill with the time, the level, cancel and finish
/// (`Dictation`, `RecordingPill`). Nothing where the host can't transcribe, or before it has said whether it can.
pub fn dictation(c: &Composer, round: f32, cx: &mut Context<Composer>) -> Option<AnyElement> {
    let status = c.speech_status()?;
    if !status["unsupported"].is_null() {
        return None;
    }
    if matches!(c.phase, Phase::Recording | Phase::Starting) {
        let started = c.started_at.filter(|_| c.phase == Phase::Recording);
        let ms = started.map_or(0, |s| s.elapsed().as_millis() as i64);
        let bars = [0.6f32, 1., 0.8, 1., 0.6].map(|k| {
            let h = (c.level * k * 110.).clamp(15., 100.) / 100. * 12.;
            div().w(px(3.)).h(px(h)).rounded_full().bg(theme::accent())
        });
        let pill = div()
            .flex()
            .flex_none()
            .h(px(round))
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .border_1()
            .border_color(theme::line_strong())
            .bg(theme::raised())
            .pr(px(2.))
            .pl(px(10.))
            .child(
                div()
                    .size(px(8.))
                    .flex_none()
                    .rounded_full()
                    .bg(if started.is_some() {
                        tw::red_500().into()
                    } else {
                        white(0.3)
                    }),
            )
            .child(
                div()
                    .text_px(11.)
                    .text_color(theme::muted())
                    .child(model::elapsed(ms)),
            )
            .child(
                div()
                    .flex()
                    .h(px(12.))
                    .w(px(48.))
                    .items_center()
                    .gap(px(2.))
                    .children(bars),
            )
            .child(
                div()
                    .id("dictation-cancel")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(white(0.1)))
                    .tooltip(tooltip::text("Cancel (Esc)"))
                    .child(icon(Icon::X, 13., theme::faint()))
                    .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_dictation(cx))),
            )
            .child({
                let on = started.is_some();
                div()
                    .id("dictation-finish")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded_full()
                    .bg(if on {
                        theme::accent_strong().into()
                    } else {
                        white(0.1)
                    })
                    .when(on, |d| d.cursor_pointer().hover(|s| s.bg(theme::accent())))
                    .tooltip(tooltip::text(format!(
                        "Finish and transcribe ({})",
                        dictation_keys()
                    )))
                    .child(icon(
                        Icon::Check,
                        13.,
                        if on {
                            gpui::white().into()
                        } else {
                            theme::faint()
                        },
                    ))
                    .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
                    .when(on, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| this.finish_dictation(cx)))
                    })
            });
        return Some(pill.into_any_element());
    }
    let cannot = super::cannot_record();
    let transcribing = c.phase == Phase::Transcribing;
    let active = !status["active"].is_null();
    let title = if transcribing {
        "Transcribing…".to_string()
    } else if let Some(why) = &cannot {
        why.clone()
    } else if !active {
        "Set up dictation: download a speech model in Settings → Voice input".into()
    } else {
        format!(
            "Dictate ({}, or hold it down while you speak)",
            dictation_keys()
        )
    };
    let disabled = cannot.is_some() || transcribing;
    let button = div()
        .id("dictate")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(round))
        .rounded(px(6.))
        .when(disabled, |d| d.opacity(0.5))
        .when(!disabled, |d| {
            d.cursor_pointer().hover(|s| s.bg(white(0.05)))
        })
        .tooltip(tooltip::text(title))
        .child(if transcribing {
            huntaway_widgets::loading::spinner(14., theme::faint())
        } else {
            icon(Icon::Mic, 14., theme::faint()).into_any_element()
        })
        // Keeps the field's selection, where what's heard goes.
        .on_mouse_down(gpui::MouseButton::Left, |_, w, _| w.prevent_default())
        .when(!disabled && active, |d| {
            d.on_click(cx.listener(|this, _, _, cx| this.start_dictation(cx)))
        });
    Some(
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .when_some(c.dictation_err.clone(), |d, e| {
                d.child(
                    div()
                        .id("dictation-err")
                        .min_w_0()
                        .truncate()
                        .text_px(11.)
                        .text_color(tw::red_400())
                        .tooltip(tooltip::text(e.clone()))
                        .child(e),
                )
            })
            .child(button)
            .into_any_element(),
    )
}

/// The dictation shortcut, as Settings → Keyboard shortcuts lists it.
fn dictation_keys() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘⇧D"
    } else {
        "Ctrl+Shift+D"
    }
}

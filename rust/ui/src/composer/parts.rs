//! The composer's parts as the React ones draw them: the rows of messages in flight, the `/` menu and its hint, the
//! mentions, the files attached and the permission mode's menu.

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement,
    ParentElement, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_protocol::domain::Steer;
use huntaway_widgets::popover::float;
use huntaway_widgets::status::icon_path;
use huntaway_widgets::text::{TextStyles, sized_text};
use huntaway_widgets::theme::{self, tw, white};
use huntaway_widgets::tooltip;
use huntaway_widgets::{Icon, icon};

use super::Composer;
use super::draft::Draft;
use super::model::{self, ModeControl, RefItem, SkillItem};
use crate::changes::comments::{Comment, line_range};
use crate::images::attachments;
use crate::task::model::widget_status;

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
fn queued_message(c: &Composer, text: &str) -> Div {
    let (body, files) = model::split_attachments(text);
    div()
        .when(!body.is_empty(), |d| {
            d.child(
                div()
                    .text_px(13.)
                    .text_color(theme::muted())
                    .line_clamp(4)
                    .child(huntaway_a11y::text(body)),
            )
        })
        .when(!files.is_empty(), |d| {
            d.child(attachments::list(&c.client, &c.host, &files).mt(px(4.)))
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
pub fn steer_row(c: &Composer, s: &Steer) -> Div {
    flight_row(huntaway_widgets::loading::spinner(12., theme::faint())).child(
        div()
            .min_w_0()
            .flex_1()
            .child(queued_message(c, &s.text))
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
) -> Div {
    flight_row(icon(Icon::Clock, 12., theme::faint()).into_any_element())
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(queued_message(c, q))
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
                .on_click(on_unqueue)
                .a11y(
                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button).title("Unqueue and edit"),
                ),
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

/// The projects and tasks a text names, each once, in the order first named (`RefChips`), in `frame`.
pub fn mentions(frame: Div, named: &[(std::ops::Range<usize>, RefItem)]) -> impl IntoElement {
    let mut items: Vec<&RefItem> = vec![];
    for (_, m) in named {
        if !items.iter().any(|i| i.value == m.value) {
            items.push(m);
        }
    }
    frame
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .text_px(12.)
        .text_color(theme::faint())
        .child(div().mr(px(2.)).child(huntaway_a11y::text("Mentions")))
        .children(items.into_iter().enumerate().map(|(n, m)| {
            let title = model::mention_title(m);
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
                .child(huntaway_a11y::open(
                    Node::new(Role::Generic).title(title.clone()),
                ))
                .tooltip(tooltip::text(title))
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
        .a11y(Node::new(Role::Generic).name("Mentions"))
}

/// A file's chip (`Chip`): its name, or a spinner while it uploads.
pub fn chip(name: &str, pending: bool) -> Div {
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

/// The files attached so far, each removable (`DraftAttachments`): `px-4 pt-1 pb-2`.
pub fn draft_attachments(c: &Composer, d: &Draft) -> impl IntoElement {
    let uploaded = d.files.iter().map(|f| {
        let shown = attachments::thumb(&c.client, &c.host, f);
        (f.id.clone(), f.name.clone(), shown.into_any_element())
    });
    let pending = d.pending.iter().map(|p| {
        (
            p.key.to_string(),
            p.name.clone(),
            chip(&p.name, true)
                .id(SharedString::from(format!("pending-{}", p.key)))
                .tooltip(tooltip::text(p.name.clone()))
                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Generic).title(p.name.clone()))
                .into_any_element(),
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
                                // Not the file under it: a press would open or download it too.
                                .occlude()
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
                                    d.opacity(0.).group_hover(group, |s| s.opacity(1.))
                                })
                                .tooltip(tooltip::text("Remove"))
                                .child(icon(Icon::X, 10., theme::muted()))
                                .on_click(move |_, _, cx| {
                                    draft.update(cx, |d, cx| d.remove(&id, cx));
                                })
                                .a11y(
                                    huntaway_a11y::Node::new(huntaway_a11y::Role::Button)
                                        .name(format!("Remove {name}"))
                                        .title("Remove"),
                                ),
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
                    .child(huntaway_a11y::text(e)),
            )
        })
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
                })
                .a11y(huntaway_a11y::Node::new(huntaway_a11y::Role::Button).disabled(!overridden));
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

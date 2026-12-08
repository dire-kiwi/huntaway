//! The thread's subagents beside it (HE-112): details/SubagentsSection.tsx's section in the column beside the thread,
//! and layout/AgentsPill.tsx's pill in the task's header where that column isn't shown. Each lists the subagents
//! (newest first, the running ones on top) as buttons that show the subagent's own thread ([`ThreadView`]'s).

use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Role};
use huntaway_client::storage::Store;
use huntaway_widgets::loading::spinner;
use huntaway_widgets::popover::Measured;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, white};
use huntaway_widgets::{Icon, Status, icon};

use super::ThreadView;
use super::model::{Subagent, SubagentStatus};

/// The key the collapsed sections are kept under in this browser (Section.tsx's `COLLAPSED_KEY`).
const COLLAPSED_KEY: &str = "ia.details.collapsed";

/// How many of the subagents are running and done (`subagentCounts`).
pub fn counts(list: &[Rc<Subagent>]) -> String {
    let running = list
        .iter()
        .filter(|s| s.status == SubagentStatus::Running)
        .count();
    let settled = list.len() - running;
    [
        (running > 0).then(|| format!("{running} running")),
        (settled > 0).then(|| format!("{settled} done")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" \u{b7} ")
}

/// What to do as a subagent is picked, before its thread is shown: close the list, show the Thread tab.
pub type OnPick = Rc<dyn Fn(&mut Window, &mut App)>;

/// The subagents as buttons that each show the subagent's own thread (`SubagentItems`).
fn items(
    thread: &Entity<ThreadView>,
    list: &[Rc<Subagent>],
    on_pick: OnPick,
    cx: &App,
) -> Vec<AnyElement> {
    let viewing = thread.read(cx).viewing().map(str::to_owned);
    list.iter()
        .map(|s| {
            let (thread, id, pick) = (thread.clone(), s.id.clone(), on_pick.clone());
            let meta: Vec<String> = s
                .agent_type
                .iter()
                .chain(s.model.iter())
                .cloned()
                .chain(
                    (s.status == SubagentStatus::Running)
                        .then(|| s.activity.clone())
                        .flatten(),
                )
                .collect();
            div()
                .id(SharedString::from(format!("subagent-item:{}", s.id)))
                .flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .px(px(8.))
                .py(px(6.))
                .hover(|d| d.bg(white(0.05)))
                .when(viewing.as_deref() == Some(s.id.as_str()), |d| {
                    d.bg(white(0.05))
                })
                .on_click(move |_, window, cx| {
                    pick(window, cx);
                    let id = id.clone();
                    thread.update(cx, |t, cx| t.show_subagent(Some(id), cx));
                })
                .child(icon(Icon::Bot, 13., theme::muted()))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .truncate()
                                .text_px(12.5)
                                .line_height(px(18.75))
                                .text_color(theme::fg())
                                .child(huntaway_a11y::text(s.title()))
                                .a11y(Node::new(Role::Text).attr("class", "block truncate")),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_px(11.)
                                .line_height(px(16.5))
                                .text_color(theme::faint())
                                .child(huntaway_a11y::text(meta.join(" \u{b7} "))),
                        ),
                )
                .child(super::subagents::status_badge(s, true))
                .a11y(Node::new(Role::Button).key(format!("subagent:{}", s.id)))
                .into_any_element()
        })
        .collect()
}

/// The Subagents section of the column beside the thread (`SubagentsSection`), when the thread has any: open unless
/// it was closed in this browser. `on_reveal` shows the Thread tab.
pub fn subagents_section(
    thread: &Entity<ThreadView>,
    store: Option<&Store>,
    on_reveal: OnPick,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let list = thread.read(cx).subagent_list();
    if list.is_empty() {
        return None;
    }
    let kept = || {
        store
            .and_then(|s| s.raw(COLLAPSED_KEY))
            .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
            .and_then(|v| v.get("subagents").and_then(serde_json::Value::as_bool))
    };
    let open_state = window.use_keyed_state("subagents-open", cx, |_, _| kept().is_none_or(|c| !c));
    let open = *open_state.read(cx);
    let store = store.cloned();
    let toggle = div()
        .id("subagents-toggle")
        .cursor_pointer()
        .child(crate::task::section::collapsible_heading("Subagents", open))
        .on_click(move |_, _, cx| {
            open_state.update(cx, |o, cx| {
                *o = !*o;
                cx.notify();
            });
            if let Some(s) = &store {
                let mut kept = s
                    .raw(COLLAPSED_KEY)
                    .and_then(|v| {
                        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&v).ok()
                    })
                    .unwrap_or_default();
                kept.insert("subagents".into(), serde_json::json!(open));
                s.set_raw(
                    COLLAPSED_KEY,
                    Some(&serde_json::Value::Object(kept).to_string()),
                );
            }
        });
    let right = div()
        .text_px(11.5)
        .line_height(px(17.25))
        .text_color(theme::faint())
        .child(huntaway_a11y::text(counts(&list)))
        .into_any_element();
    let body = open.then(|| {
        div()
            .id("subagents-list")
            .mx(px(-8.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(items(thread, &list, on_reveal, cx))
            .a11y(Node::new(Role::Generic).attr("data-subagents", ""))
            .into_any_element()
    });
    Some(
        crate::task::section::section_with(toggle.into_any_element(), Some(right), body)
            .into_any_element(),
    )
}

/// The header's pill (`AgentsPill`): how many subagents are running and done, opening the list of them; nothing while
/// the thread has none.
pub struct AgentsPill {
    thread: Entity<ThreadView>,
    on_reveal: OnPick,
    open: bool,
    at: Measured,
    /// What cuts the pill off (its ancestors' clip, the task view's), as last drawn.
    clip: Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
}

impl AgentsPill {
    pub fn new(
        thread: Entity<ThreadView>,
        on_reveal: OnPick,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        cx.observe(&thread, |_, _, cx| cx.notify()).detach();
        AgentsPill {
            thread,
            on_reveal,
            open: false,
            at: Measured::default(),
            clip: Rc::default(),
        }
    }

    /// Whether it has subagents to list (and so is drawn).
    pub fn shows(&self, cx: &App) -> bool {
        !self.thread.read(cx).subagent_list().is_empty()
    }

    fn set_open(&mut self, open: bool, cx: &mut gpui::Context<Self>) {
        self.open = open;
        OPEN_LIST.with(|o| *o.borrow_mut() = open.then(|| cx.entity().downgrade()));
        cx.notify();
    }
}

impl gpui::Render for AgentsPill {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let list = self.thread.read(cx).subagent_list();
        if list.is_empty() {
            return div().into_any_element();
        }
        let narrow = huntaway_widgets::narrow(window);
        let open = self.open;
        let running = list.iter().any(|s| s.status == SubagentStatus::Running);
        let pill = div()
            .id("agents-pill")
            .relative()
            .flex()
            .flex_none()
            .h(px(28.))
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(if running {
                theme::alpha(theme::status(Status::InProgress), 0.4)
            } else {
                theme::line().into()
            })
            .px(px(8.))
            .text_px(12.)
            .line_height(px(18.))
            .text_color(if running { theme::fg() } else { theme::muted() })
            .hover(|d| d.bg(white(0.05)))
            .child(self.at.measure())
            .child({
                let clip = self.clip.clone();
                gpui::canvas(
                    move |_, window, _| clip.set(Some(window.content_mask().bounds)),
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0()
            })
            .child(if running {
                spinner(12., theme::status(Status::InProgress)).into_any_element()
            } else {
                icon(Icon::Bot, 13., theme::muted()).into_any_element()
            })
            .child(huntaway_a11y::text("Agents"))
            .child(
                div()
                    .text_color(theme::faint())
                    .child(huntaway_a11y::text(counts(&list))),
            )
            .child(icon(Icon::ChevronDown, 11., theme::faint()))
            .on_click(cx.listener(move |p, _, _, cx| p.set_open(!open, cx)))
            .when(!open, |d| {
                d.tooltip(huntaway_widgets::tooltip::text("Subagents in this thread"))
            })
            .a11y(
                Node::new(Role::Button)
                    .title("Subagents in this thread")
                    .expanded(open),
            );
        let me = cx.entity().downgrade();
        let reveal = self.on_reveal.clone();
        let on_pick: OnPick = Rc::new(move |window, cx| {
            let _ = me.update(cx, |p, cx| p.set_open(false, cx));
            reveal(window, cx);
        });
        let menu = open.then(|| {
            let panel = div()
                .id("agents-list")
                .occlude()
                .flex()
                .flex_col()
                .max_h(px(384.))
                .overflow_y_scroll()
                .rounded(px(8.))
                .border_1()
                .border_color(theme::line_strong())
                .bg(theme::panel_2())
                .p(px(4.))
                .shadow(theme::shadow_xl(0.25))
                .on_mouse_down_out(cx.listener(|p, _, _, cx| p.set_open(false, cx)))
                .children(items(&self.thread, &list, on_pick, cx));
            let viewport = window.viewport_size();
            if narrow {
                // A sheet along the window's bottom (`fixed inset-x-2 bottom-2 max-h-[60%]`).
                let panel = panel
                    .w(viewport.width - px(16.))
                    .max_h(viewport.height * 0.6)
                    .a11y(
                        Node::new(Role::Generic)
                            .attr("class", "fixed inset-x-2 bottom-2 shadow-xl"),
                    );
                gpui::deferred(
                    gpui::anchored()
                        .position(gpui::point(px(8.), viewport.height - px(8.)))
                        .anchor(Anchor::BottomLeft)
                        .child(panel),
                )
                .priority(3)
                .into_any_element()
            } else {
                // Under the pill, lined up with its right edge, unless that would put it past what cuts it off on the
                // left (the task view, the window); then as far right as fits (`usePlace`).
                let edge = px(8.);
                let (mut lo, mut hi) = (edge, viewport.width - edge);
                if let Some(c) = self.clip.get() {
                    lo = lo.max(c.left() + edge);
                    hi = hi.min(c.right() - edge);
                }
                let width = px(384.).min(hi - lo).max(px(0.));
                let panel = panel
                    .w(width)
                    .a11y(Node::new(Role::Generic).attr("class", "absolute top-full shadow-xl"));
                match self.at.get() {
                    Some(b) => {
                        let left = lo.max(b.right().min(hi) - width);
                        huntaway_widgets::popover::float_at(
                            gpui::point(left, b.bottom() + px(6.)),
                            3,
                            panel,
                        )
                        .into_any_element()
                    }
                    None => div().into_any_element(),
                }
            }
        });
        div()
            .relative()
            .flex_none()
            .child(pill)
            .children(menu)
            .into_any_element()
    }
}

thread_local! {
    /// The Agents pill whose list is open, which Escape closes first.
    static OPEN_LIST: std::cell::RefCell<Option<gpui::WeakEntity<AgentsPill>>> = const { std::cell::RefCell::new(None) };
}

/// Escape before the task panel takes it: an open Agents list closes, else a subagent's own thread goes back. True
/// if it did either.
pub fn escape(cx: &mut App) -> bool {
    if let Some(pill) = OPEN_LIST
        .with(|o| o.borrow_mut().take())
        .and_then(|p| p.upgrade())
        && close_open_list(&pill, cx)
    {
        return true;
    }
    super::back_from_subagent(cx)
}

/// Escape with the Agents list open closes it (before going back from a subagent's thread, or closing the task). True
/// if it was open.
pub fn close_open_list(pill: &Entity<AgentsPill>, cx: &mut App) -> bool {
    pill.update(cx, |p, cx| {
        let was = p.open;
        if was {
            p.set_open(false, cx);
        }
        was
    })
}

//! Pens (board/Pens.tsx and penModel.ts): a profile's named sets of tasks, its board's tabs. Each host keeps its own,
//! and a profile's board spans hosts, so its tabs are the pens merged by name: a tab is every host's pen of that name,
//! and a task is in it if it's in its host's one. Here are the tabs as the board works them out ([`pen_tabs`],
//! [`tab_counts`], [`in_tab`], [`pen_label`]), the tab bar ([`tab_bar`]), the label over a card in a pen
//! ([`card_label`]) and the dialog that names a pen ([`name_modal`]).

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, App, Entity, Hsla, IntoElement, ParentElement, Rgba, SharedString, Styled, Window,
    div, prelude::*, px, rgb,
};
use huntaway_client::board::{Board, HostItem};
use huntaway_editor::TextInput;
use huntaway_protocol::domain::{Pen, PenColor, Task, TaskKind, TaskType};
use huntaway_widgets::controls::Button;
use huntaway_widgets::modal::{Modal, modal_footer};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, white};
use huntaway_widgets::{Icon, icon};

use crate::extras::Extras;

/// The Active view under All (HA-292): every task in an active pen, in a row for each. A pen's key is trimmed, so it
/// never starts with a space as these do.
pub const ACTIVE_VIEW: &str = " active";
/// The Inactive view.
pub const INACTIVE_VIEW: &str = " inactive";

pub fn is_pen_view(key: &str) -> bool {
    key == ACTIVE_VIEW || key == INACTIVE_VIEW
}

/// A profile board's tab: its pens of one name (in any case) on each host.
#[derive(Clone, Debug)]
pub struct PenTab {
    /// Its name in lower case, which names it on every host.
    pub key: String,
    pub name: String,
    pub pens: Vec<HostItem<Pen>>,
    /// Shown as a tab: one of its pens is.
    pub active: bool,
    /// Its first pen's colour (the board's own host's, if it has one).
    pub color: PenColor,
}

pub fn pen_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// A pen colour's base (backgrounds and borders) and its text shade on the dark theme (`PEN_COLORS`).
pub fn pen_rgb(color: PenColor) -> (Rgba, Rgba) {
    let (base, dark) = match color {
        PenColor::Blue => (0x3b82f6, 0x93c5fd),
        PenColor::Orange => (0xf97316, 0xfdba74),
        PenColor::Green => (0x22c55e, 0x86efac),
        PenColor::Pink => (0xec4899, 0xf9a8d4),
        PenColor::Violet => (0x8b5cf6, 0xc4b5fd),
        PenColor::Teal => (0x14b8a6, 0x5eead4),
        PenColor::Amber => (0xf59e0b, 0xfcd34d),
        PenColor::Red => (0xef4444, 0xfca5a5),
        PenColor::Lime => (0x84cc16, 0xbef264),
        PenColor::Indigo => (0x6366f1, 0xa5b4fc),
    };
    (rgb(base), rgb(dark))
}

/// How something in a pen's colour looks (`penStyle`): text in its shade, on its base at `strength` percent, with a
/// border at two and a half times that.
pub fn pen_style(color: PenColor, strength: f32) -> (Hsla, Hsla, Hsla) {
    let (base, dark) = pen_rgb(color);
    (
        dark.into(),
        alpha(base, strength / 100.),
        alpha(base, (strength * 2.5).min(100.) / 100.),
    )
}

/// The profile on each host, as `<host>:<profile id>`, of the profile named `name`.
pub fn profile_ids(board: &Board, name: &str) -> HashSet<String> {
    board
        .profiles
        .iter()
        .filter(|p| p.name == name)
        .map(|p| format!("{}:{}", p.host_id, p.id))
        .collect()
}

/// The tabs of a profile's pens (`profiles`: the profile on each host, as `<host>:<profile id>`), in their order: by
/// the place of each among its host's pens, the board's own host's first (`penTabs`).
pub fn pen_tabs(
    pens: &[HostItem<Pen>],
    profiles: &HashSet<String>,
    local_host: Option<&str>,
) -> Vec<PenTab> {
    let mut by_host: Vec<(String, Vec<&HostItem<Pen>>)> = Vec::new();
    for p in pens {
        if !profiles.contains(&format!("{}:{}", p.host_id, p.profile_id)) {
            continue;
        }
        match by_host.iter_mut().find(|(h, _)| **h == *p.host_id) {
            Some((_, list)) => list.push(p),
            None => by_host.push((p.host_id.to_string(), vec![p])),
        }
    }
    // Each pen's place among its host's, from 0.
    let mut place: HashMap<(String, String), usize> = HashMap::new();
    for (host, list) in &by_host {
        let mut sorted = list.clone();
        sorted.sort_by(|a, b| a.position.total_cmp(&b.position));
        for (i, p) in sorted.iter().enumerate() {
            place.insert((host.clone(), p.id.clone()), i);
        }
    }
    // The board's own host first (a stable sort keeps the rest in order).
    by_host.sort_by_key(|(h, _)| Some(h.as_str()) != local_host);
    let mut tabs: Vec<(PenTab, Vec<usize>)> = Vec::new();
    for (host, list) in &by_host {
        for p in list {
            let key = pen_key(&p.name);
            let at = place
                .get(&(host.clone(), p.id.clone()))
                .copied()
                .unwrap_or(0);
            match tabs.iter_mut().find(|(t, _)| t.key == key) {
                Some((t, order)) => {
                    t.pens.push((*p).clone());
                    t.active |= p.active;
                    order.push(at);
                }
                None => tabs.push((
                    PenTab {
                        key,
                        name: p.name.clone(),
                        pens: vec![(*p).clone()],
                        active: p.active,
                        color: p.color,
                    },
                    vec![at],
                )),
            }
        }
    }
    let local = |t: &PenTab| !t.pens.iter().any(|p| Some(&*p.host_id) == local_host);
    tabs.sort_by(|(a, ao), (b, bo)| {
        let (am, bm) = (ao.iter().min(), bo.iter().min());
        am.cmp(&bm)
            .then_with(|| local(a).cmp(&local(b)))
            .then_with(|| compare_keys(&a.key, &b.key))
    });
    tabs.into_iter().map(|(t, _)| t).collect()
}

/// `localeCompare` for keys, near enough: by their lower case, then as they are.
fn compare_keys(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b))
}

/// Whether a task is in the tab's pens.
pub fn in_tab(tab: &PenTab, host: &str, t: &Task) -> bool {
    t.pen_id
        .as_deref()
        .is_some_and(|pen| tab.pens.iter().any(|p| &*p.host_id == host && p.id == pen))
}

/// The tabs a view has a row for.
pub fn view_tabs<'a>(tabs: &'a [PenTab], view: &str) -> Vec<&'a PenTab> {
    tabs.iter()
        .filter(|t| t.active == (view == ACTIVE_VIEW))
        .collect()
}

/// Whether a task can go in a pen: one on the board.
pub fn can_pen(t: &Task) -> bool {
    !(t.kind != TaskKind::Task
        || matches!(
            t.task_type,
            Some(TaskType::Assistant | TaskType::Routine | TaskType::Pens | TaskType::Pen)
        ))
}

/// How many of `tasks` each tab has, by key, "" (All) for all of them, and the Active and Inactive views theirs.
pub fn tab_counts(tabs: &[PenTab], tasks: &[&HostItem<Task>]) -> HashMap<String, usize> {
    let mut m = HashMap::from([
        (String::new(), tasks.len()),
        (ACTIVE_VIEW.to_string(), 0),
        (INACTIVE_VIEW.to_string(), 0),
    ]);
    for tab in tabs {
        let n = tasks.iter().filter(|t| in_tab(tab, &t.host_id, t)).count();
        m.insert(tab.key.clone(), n);
        *m.entry(
            if tab.active {
                ACTIVE_VIEW
            } else {
                INACTIVE_VIEW
            }
            .to_string(),
        )
        .or_default() += n;
    }
    m
}

/// What the label on a task's card says of its pen (`penLabel`): its tab's key, name and colour on its profile's
/// board, the pen of that name on the board's own host naming and colouring it if it has one.
pub struct PenLabel {
    pub key: String,
    pub name: String,
    pub color: PenColor,
}

pub fn pen_label(board: &Board, host: &str, t: &Task) -> Option<PenLabel> {
    let pen_id = t.pen_id.as_deref()?;
    let pen = board
        .pens
        .iter()
        .find(|p| &*p.host_id == host && p.id == pen_id)?;
    let profile_of = |p: &HostItem<Pen>| {
        board
            .profiles
            .iter()
            .find(|x| x.host_id == p.host_id && x.id == p.profile_id)
            .map(|x| x.name.clone())
    };
    let profile = profile_of(pen)?;
    let key = pen_key(&pen.name);
    let local = board.local_host_id.as_deref();
    let tab = if Some(&*pen.host_id) == local {
        pen
    } else {
        board
            .pens
            .iter()
            .find(|p| {
                Some(&*p.host_id) == local
                    && pen_key(&p.name) == key
                    && profile_of(p).as_deref() == Some(profile.as_str())
            })
            .unwrap_or(pen)
    };
    Some(PenLabel {
        key,
        name: tab.name.clone(),
        color: tab.color,
    })
}

/// A tab of the bar: `h-8 border-b-2 px-2.5 text-[12.5px]`, the accent under the picked one.
fn tab_frame(id: impl Into<SharedString>, selected: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .border_b_2()
        .border_color(if selected {
            theme::accent().into()
        } else {
            gpui::transparent_black()
        })
        .text_color(if selected {
            theme::fg()
        } else {
            theme::muted()
        })
        .cursor_pointer()
        .when(!selected, |d| d.hover(|s| s.text_color(theme::fg())))
}

fn count(n: usize) -> impl IntoElement {
    div()
        .text_px(11.)
        .line_height(px(16.5))
        .text_color(theme::faint())
        .child(huntaway_a11y::text(n.to_string()))
}

/// The profile board's tab bar (`PenTabs`): All, its Active and Inactive views, then a tab for each active pen and
/// the one picked; the button that makes a pen; the inactive pens, the picked pen's thread and the pens thread.
pub fn tab_bar(this: &Entity<Extras>, window: &mut Window, cx: &App) -> AnyElement {
    let e = this.read(cx);
    let tabs = e.tabs();
    let counts = e.counts(&tabs);
    let selected = e.pen_tab.clone();
    let shown: Vec<&PenTab> = tabs
        .iter()
        .filter(|t| t.active || t.key == selected)
        .collect();
    let inactive = tabs.iter().filter(|t| !t.active).count();
    let picked = tabs.iter().find(|t| t.key == selected).cloned();
    let narrow = huntaway_widgets::narrow(window);
    let n = |k: &str| counts.get(k).copied().unwrap_or(0);

    let pick = |key: String| {
        let this = this.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            this.update(cx, |e, cx| e.pick_tab(key.clone(), cx));
        }
    };
    let tab = |key: &str, label: &str, pen: Option<&PenTab>| {
        let sel = selected == key;
        tab_frame(format!("pen-tab-{key}"), sel)
            .px(px(10.))
            .text_px(12.5)
            .line_height(px(18.75))
            .when(pen.is_some_and(|p| !p.active), |d| d.italic())
            .when_some(pen, |d, p| {
                d.child(icon(Icon::Fence, 12., pen_rgb(p.color).0))
            })
            .child(
                div()
                    .max_w(px(200.))
                    .truncate()
                    .child(huntaway_a11y::text(label.to_string())),
            )
            .child(count(n(key)))
            .on_click(pick(key.to_string()))
    };
    let view = |key: &str, label: &str, i: Icon| {
        tab_frame(format!("pen-view-{}", key.trim()), selected == key)
            .px(px(8.))
            .text_px(12.)
            .line_height(px(18.))
            .child(icon(
                i,
                12.,
                if selected == key {
                    theme::fg()
                } else {
                    theme::muted()
                },
            ))
            .child(huntaway_a11y::text(label.to_string()))
            .child(count(n(key)))
            .on_click(pick(key.to_string()))
    };
    let thread_button = |id: &str, ic: Icon, label: String| {
        Button::new(SharedString::from(id.to_string()))
            .ghost()
            .small()
            .icon(ic, if ic == Icon::CirclePause { 13. } else { 14. })
            .when(!narrow || id == "inactive-pens", |b| b.label(label))
    };
    let new_pen = {
        let this = this.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            this.update(cx, |e, cx| e.start_naming(None, window, cx));
        }
    };

    div()
        .id("pen-tabs")
        .flex()
        .flex_none()
        .items_end()
        .gap(px(2.))
        .h(px(36.))
        .px(px(if narrow { 6. } else { 12. }))
        .border_b_1()
        .border_color(theme::line())
        .overflow_x_scroll()
        .child(tab("", "All", None))
        .when(!tabs.is_empty(), |d| {
            d.child(view(ACTIVE_VIEW, "Active", Icon::CirclePlay))
                .child(view(INACTIVE_VIEW, "Inactive", Icon::CirclePause))
                .child(
                    div()
                        .flex_none()
                        .mx(px(4.))
                        .mb(px(8.))
                        .h(px(16.))
                        .w(px(1.))
                        .bg(theme::line()),
                )
        })
        .children(shown.iter().map(|t| tab(&t.key, &t.name, Some(t))))
        .child(
            div()
                .id("new-pen")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .mb(px(4.))
                .size(px(24.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(white(0.05)))
                .child(icon(Icon::Plus, 14., theme::faint()))
                .on_click(new_pen),
        )
        .child(
            div()
                .ml_auto()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .pb(px(4.))
                .when(inactive > 0, |d| {
                    d.child(thread_button(
                        "inactive-pens",
                        Icon::CirclePause,
                        format!("{inactive} inactive"),
                    ))
                })
                .when_some(picked, |d, p| {
                    d.child(thread_button(
                        "pen-thread",
                        Icon::MessageSquare,
                        format!("{} thread", p.name),
                    ))
                })
                .child(thread_button(
                    "pens-thread",
                    Icon::MessagesSquare,
                    "Pens thread".into(),
                )),
        )
        .into_any_element()
}

/// The label over a card whose task is in a pen (`CardPenLabel`): the pen's name in its colour, on a tab that sits on
/// the card's top edge. Clicking it opens the pen's tab.
pub fn card_label(this: &Entity<Extras>, task_id: &str, cx: &App) -> Option<AnyElement> {
    let e = this.read(cx);
    let t = e.board.tasks.get(task_id)?;
    let label = pen_label(&e.board, &t.host_id, t)?;
    let (text, bg, border) = pen_style(label.color, 16.);
    let key = label.key.clone();
    let this = this.clone();
    Some(
        div()
            .id(SharedString::from(format!("pen-label-{task_id}")))
            .ml(px(8.))
            .flex()
            .flex_none()
            .self_start()
            .items_center()
            .gap(px(4.))
            .max_w(px(220.))
            .rounded_t(px(6.))
            .border_1()
            .border_b_0()
            .border_color(border)
            .bg(bg)
            .px(px(6.))
            .text_px(10.5)
            .line_height(px(15.))
            .text_color(text)
            .cursor_pointer()
            .child(icon(Icon::Fence, 10., text))
            .child(div().truncate().child(huntaway_a11y::text(label.name)))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                this.update(cx, |e, cx| e.pick_tab(key.clone(), cx));
            })
            .into_any_element(),
    )
}

/// The card menu's Pen submenu for `task` (Pens.tsx's `penMenu`): its pens, New pen…, Out of its pen; for the picked
/// tasks when `task` is one of them. HOOK(G2.3, the pens' card menu): empty until it's built.
pub fn card_menu(
    _this: &Entity<Extras>,
    _task: &crate::model::HTask,
    _picked: &[String],
    _cx: &App,
) -> Vec<huntaway_widgets::menu::MenuItem> {
    vec![]
}

/// The pen being named: a new one, or `renaming` one.
pub struct Naming {
    pub renaming: Option<PenTab>,
    pub input: Entity<TextInput>,
    pub busy: bool,
    pub error: Option<String>,
}

/// The dialog that names a pen (`PenNameModal`), to make one or rename one.
pub fn name_modal(this: &Entity<Extras>, cx: &App) -> Option<AnyElement> {
    let e = this.read(cx);
    let naming = e.naming.as_ref()?;
    let title = match &naming.renaming {
        Some(t) => format!("Rename the {} pen", t.name),
        None => "New pen".into(),
    };
    let action = if naming.renaming.is_some() {
        "Rename"
    } else {
        "Create pen"
    };
    let empty = naming.input.read(cx).text().trim().is_empty();
    let close = {
        let this = this.clone();
        move |_: &mut Window, cx: &mut App| this.update(cx, |e, cx| e.stop_naming(cx))
    };
    let save = {
        let this = this.clone();
        move |_: &mut Window, cx: &mut App| this.update(cx, |e, cx| e.save_naming(cx))
    };
    let save_click = save.clone();
    let cancel = close.clone();
    Some(
        Modal::new("pen-name", title, close)
            .max_width(448.)
            .on_submit(save)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(naming.input.clone())
                    .child(
                        div()
                            .text_px(12.)
                            .line_height(px(18.))
                            .text_color(theme::faint())
                            .child(huntaway_a11y::text("A pen holds tasks from any of the profile's projects, and shows as a tab on its board.")),
                    )
                    .child(
                        modal_footer()
                            .when_some(naming.error.clone(), |d, err| {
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
                                    .child(
                                        Button::new("pen-cancel")
                                            .ghost()
                                            .label("Cancel")
                                            .on_click(move |_, w, cx| cancel(w, cx)),
                                    )
                                    .child(
                                        Button::new("pen-save")
                                            .primary()
                                            .label(action)
                                            .disabled(naming.busy || empty)
                                            .on_click(move |_, w, cx| save_click(w, cx)),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn pen(host: &str, id: &str, name: &str, position: f64, active: bool) -> HostItem<Pen> {
        HostItem {
            host_id: Arc::from(host),
            item: Arc::new(Pen {
                id: id.into(),
                profile_id: "p".into(),
                name: name.into(),
                position,
                active,
                thread_id: None,
                color: PenColor::Blue,
                created_at: String::new(),
                updated_at: String::new(),
                task_count: 0,
            }),
        }
    }

    #[test]
    fn tabs_merge_pens_by_name_in_their_places() {
        let pens = vec![
            pen("b", "b1", "Later", 0., false),
            pen("a", "a2", "Today", 1., true),
            pen("a", "a1", "Release", 0., true),
            pen("b", "b2", "today", 1., false),
            pen("c", "c1", "Other profile", 0., true),
        ];
        let profiles: HashSet<String> = ["a:p", "b:p"].into_iter().map(String::from).collect();
        let tabs = pen_tabs(&pens, &profiles, Some("a"));
        let keys: Vec<&str> = tabs.iter().map(|t| t.key.as_str()).collect();
        // Place 0 on the board's own host first, then place 0 elsewhere, then place 1.
        assert_eq!(keys, ["release", "later", "today"]);
        let today = &tabs[2];
        assert_eq!(today.name, "Today");
        assert_eq!(today.pens.len(), 2);
        assert!(today.active);
        assert!(!tabs[1].active);
        assert_eq!(view_tabs(&tabs, ACTIVE_VIEW).len(), 2);
        assert_eq!(view_tabs(&tabs, INACTIVE_VIEW)[0].key, "later");
    }

    #[test]
    fn keys_are_trimmed_and_lower_case() {
        assert_eq!(pen_key("  Billing Rework "), "billing rework");
        assert!(is_pen_view(ACTIVE_VIEW) && !is_pen_view("active"));
    }
}

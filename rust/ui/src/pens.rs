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
use huntaway_a11y::{Node, Role};
use huntaway_client::board::{Board, HostItem};
use huntaway_client::storage::PEN_TAB;
use huntaway_editor::TextInput;
use huntaway_protocol::domain::{Pen, PenColor, Task, TaskKind, TaskType};
use huntaway_widgets::controls::Button;
use huntaway_widgets::menu::{ContextMenu, Lead, MenuClosed, MenuItem};
use huntaway_widgets::modal::{ConfirmModal, Modal, modal_footer};
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, alpha, white};
use huntaway_widgets::{Icon, icon};
use serde_json::{Value, json};

use crate::extras::Extras;
use crate::stacks::T;
use gpui::Context;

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

/// Which of the tasks made on a pen's tab aren't on it, if any.
fn left_off(made: &[T]) -> Option<String> {
    let left: Vec<&str> = made
        .iter()
        .filter(|t| !can_pen(t))
        .map(|t| t.title.as_str())
        .collect();
    (!left.is_empty()).then(|| {
        format!(
            "{} isn't on this tab: its host has no pens",
            left.join(", ")
        )
    })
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

// ---- what the board does with pens (penModel.ts) ------------------------------------------------------------------

impl Extras {
    /// The page's state, if it's still there.
    pub fn app_state(&self) -> Option<Entity<crate::app::AppState>> {
        self.app.as_ref()?.upgrade()
    }

    /// The tab a profile's board was last on (`ia.pen.<profile>`).
    pub fn saved_tab(&self, profile: &str, cx: &App) -> Option<String> {
        let app = self.app_state()?;
        PEN_TAB.of(profile).get(&app.read(cx).store)
    }

    /// Keeps the tab a profile's board shows (All keeps none).
    pub fn save_tab(&self, profile: &str, key: &str, cx: &App) {
        if let Some(app) = self.app_state() {
            PEN_TAB
                .of(profile)
                .set(&app.read(cx).store, (!key.is_empty()).then_some(key));
        }
    }

    /// The pens' rows collapsed to their headers on the profile's board (`ia.pen.collapsed.<profile>`).
    pub fn collapsed_lanes(&self, cx: &App) -> HashSet<String> {
        let (Some(app), Some(profile)) = (self.app_state(), self.profile_name()) else {
            return HashSet::new();
        };
        app.read(cx)
            .store
            .raw(&format!("ia.pen.collapsed.{profile}"))
            .and_then(|j| serde_json::from_str::<Vec<String>>(&j).ok())
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    /// Collapses a pen's row to its header, or opens it again.
    pub fn toggle_lane(&mut self, key: &str, cx: &mut Context<Self>) {
        let (Some(app), Some(profile)) = (self.app_state(), self.profile_name()) else {
            return;
        };
        let mut list: Vec<String> = app
            .read(cx)
            .store
            .raw(&format!("ia.pen.collapsed.{profile}"))
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        match list.iter().position(|k| k == key) {
            Some(i) => {
                list.remove(i);
            }
            None => list.push(key.to_string()),
        }
        let text = serde_json::to_string(&list).unwrap_or_default();
        app.read(cx)
            .store
            .set_raw(&format!("ia.pen.collapsed.{profile}"), Some(&text));
        cx.notify();
    }

    /// Says why a change of pens failed, under the tab bar (and over a project's board).
    pub fn fail(&mut self, msg: String, cx: &mut Context<Self>) {
        self.error = Some(msg);
        cx.notify();
    }

    /// Runs `calls` side by side, and once all have tried, says why the first that failed did (`allTried`, `attempt`).
    fn attempt(&mut self, calls: Vec<(String, &'static str, Value)>, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let opened = self.opened;
        cx.spawn(async move |this, cx| {
            let tries = calls.into_iter().map(|(host, method, payload)| {
                let client = client.clone();
                async move { client.mutate(&host, method, payload).await }
            });
            let results = futures::future::join_all(tries).await;
            if let Some(e) = results.into_iter().find_map(Result::err) {
                let msg = crate::task::model::error_text(&e).unwrap_or_default();
                let _ = this.update(cx, |e, cx| e.fail_on(opened, msg, cx));
            }
        })
        .detach();
    }

    /// [`Extras::fail`], unless the board the change was made from (the `opened`th) has been left.
    fn fail_on(&mut self, opened: u64, msg: String, cx: &mut Context<Self>) {
        if self.opened == opened {
            self.fail(msg, cx);
        }
    }

    /// Moves `tasks` into pen `name` (made on a host that has none by it), or with `None` out of their pens
    /// (`moveToPen`).
    pub fn move_to_pen(&mut self, tasks: Vec<T>, name: Option<String>, cx: &mut Context<Self>) {
        let calls = tasks
            .iter()
            .filter(|t| can_pen(t))
            .filter_map(|t| {
                let pen = match &name {
                    None => None,
                    Some(n) => match self.board.pens.iter().find(|p| {
                        p.host_id == t.host_id
                            && p.profile_id == t.profile_id
                            && pen_key(&p.name) == pen_key(n)
                    }) {
                        Some(p) => Some(Some(p.id.clone())),
                        None => Some(None),
                    },
                };
                // Already there: nothing to do.
                let same = match (&name, &pen) {
                    (None, _) => t.pen_id.is_none(),
                    (Some(_), Some(Some(id))) => t.pen_id.as_deref() == Some(id.as_str()),
                    _ => false,
                };
                (!same).then(|| {
                    (
                        t.host_id.to_string(),
                        "tasks.update",
                        json!({"id": t.id, "patch": {"pen": name}}),
                    )
                })
            })
            .collect();
        self.attempt(calls, cx);
    }

    /// Puts what New task made on a pen's tab in the pen, and says which of them can't go there (`onCreated`).
    pub fn made_on_tab(&mut self, made: Vec<T>, pen: String, cx: &mut Context<Self>) {
        if let Some(left) = left_off(&made) {
            self.fail(left, cx);
        }
        self.move_to_pen(made, Some(pen), cx);
    }

    /// Does `patch` (a name, `active`, a colour) to each of the tab's pens (`changeTab`).
    pub fn change_tab(&mut self, tab: &PenTab, patch: Value, cx: &mut Context<Self>) {
        let calls = tab
            .pens
            .iter()
            .map(|p| {
                (
                    p.host_id.to_string(),
                    "pens.update",
                    json!({"id": p.id, "patch": patch}),
                )
            })
            .collect();
        self.attempt(calls, cx);
    }

    /// Moves a tab to place `to` among `tabs` (inactive ones too), on each host its pens are on (`moveTab`).
    pub fn move_tab(&mut self, tabs: &[PenTab], tab: &PenTab, to: usize, cx: &mut Context<Self>) {
        let mut order: Vec<&PenTab> = tabs.iter().filter(|t| t.key != tab.key).collect();
        order.insert(to.min(order.len()), tab);
        let calls = tab
            .pens
            .iter()
            .map(|p| {
                let index = order
                    .iter()
                    .flat_map(|t| t.pens.iter().filter(|x| x.host_id == p.host_id))
                    .position(|x| x.id == p.id)
                    .unwrap_or(0);
                (
                    p.host_id.to_string(),
                    "pens.update",
                    json!({"id": p.id, "patch": {"index": index}}),
                )
            })
            .collect();
        self.attempt(calls, cx);
    }

    /// The profile on each connected host, the board's own host first (`byHost`).
    fn profile_hosts(&self) -> Vec<(String, String)> {
        let Some(name) = self.profile_name() else {
            return vec![];
        };
        let mut out: Vec<(String, String, bool)> = self
            .board
            .profiles
            .iter()
            .filter(|p| p.name == name)
            .filter_map(|p| {
                let h = self.board.hosts.iter().find(|h| *h.id == *p.host_id)?;
                h.connected
                    .then(|| (p.host_id.to_string(), p.id.clone(), h.local))
            })
            .collect();
        out.sort_by_key(|(_, _, local)| !*local);
        out.into_iter().map(|(h, p, _)| (h, p)).collect()
    }

    /// Opens the thread `method` answers (`pens.thread`, `pens.penThread`) beside the board.
    fn open_thread(
        &mut self,
        host: String,
        method: &'static str,
        payload: Value,
        cx: &mut Context<Self>,
    ) {
        let (Some(client), Some(app)) = (self.client.clone(), self.app_state()) else {
            return;
        };
        let opened = self.opened;
        cx.spawn(
            async move |this, cx| match client.mutate(&host, method, payload).await {
                Ok(t) => {
                    if let Some(id) = t["id"].as_str() {
                        app.update(cx, |a, cx| a.open_task(id, cx));
                    }
                }
                Err(e) => {
                    let msg = crate::task::model::error_text(&e).unwrap_or_default();
                    let _ = this.update(cx, |e, cx| e.fail_on(opened, msg, cx));
                }
            },
        )
        .detach();
    }

    /// Opens the profile's pens thread, made the first time (`openPensThread`).
    pub fn open_pens_thread(&mut self, cx: &mut Context<Self>) {
        match self.profile_hosts().into_iter().next() {
            Some((host, profile)) => {
                self.open_thread(host, "pens.thread", json!({"profile_id": profile}), cx)
            }
            None => self.fail("No host with this profile is connected".into(), cx),
        }
    }

    /// Opens a tab's pen's own thread, made the first time (`openPenThread`).
    pub fn open_pen_thread(&mut self, tab: &PenTab, cx: &mut Context<Self>) {
        let local = self.board.local_host_id.clone();
        let pen = tab
            .pens
            .iter()
            .find(|p| Some(p.host_id.to_string()) == local)
            .or(tab.pens.first());
        if let Some(p) = pen {
            self.open_thread(
                p.host_id.to_string(),
                "pens.penThread",
                json!({"id": p.id}),
                cx,
            );
        }
    }

    fn show_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        title: Option<SharedString>,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| ContextMenu::new(at, title, items, window, cx));
        cx.subscribe(&menu, |e, _, _: &MenuClosed, cx| {
            e.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some(menu);
        cx.notify();
    }

    /// A tab's menu (`tabMenu`): its thread, rename, colour, active, its place, delete.
    pub fn open_tab_menu(
        &mut self,
        tab: PenTab,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let tabs = self.tabs();
        let i = tabs.iter().position(|t| t.key == tab.key).unwrap_or(0);
        let mut items = vec![];
        {
            let (this, tab) = (this.clone(), tab.clone());
            items.push(
                MenuItem::new("Open its thread")
                    .on_select(move |_, cx| this.update(cx, |e, cx| e.open_pen_thread(&tab, cx))),
            );
        }
        {
            let (this, tab) = (this.clone(), tab.clone());
            items.push(
                MenuItem::new("Rename…")
                    .divider()
                    .on_select(move |window, cx| {
                        let tab = tab.clone();
                        this.update(cx, |e, cx| e.start_naming(Some(tab), vec![], window, cx))
                    }),
            );
        }
        {
            // The menu closes as an item is picked, so the colours open in a menu of their own where it was.
            let (this, tab) = (this.clone(), tab.clone());
            items.push(MenuItem::new("Colour…").on_select(move |window, cx| {
                let tab = tab.clone();
                let this2 = this.clone();
                window.defer(cx, move |window, cx| {
                    this2.update(cx, |e, cx| e.open_color_menu(tab, at, window, cx))
                });
            }));
        }
        {
            let (this, tab) = (this.clone(), tab.clone());
            items.push(
                MenuItem::new(if tab.active {
                    "Mark inactive"
                } else {
                    "Mark active"
                })
                .on_select(move |_, cx| {
                    let tab = tab.clone();
                    this.update(cx, |e, cx| {
                        if tab.active && e.pen_tab == tab.key {
                            e.pick_tab(String::new(), cx);
                        }
                        e.change_tab(&tab, json!({"active": !tab.active}), cx)
                    })
                }),
            );
        }
        if i > 0 {
            let (this, tab, tabs) = (this.clone(), tab.clone(), tabs.clone());
            items.push(
                MenuItem::new("Move left")
                    .divider()
                    .on_select(move |_, cx| {
                        this.update(cx, |e, cx| e.move_tab(&tabs, &tab, i - 1, cx))
                    }),
            );
        }
        if i + 1 < tabs.len() {
            let (this, tab, tabs) = (this.clone(), tab.clone(), tabs.clone());
            let item = MenuItem::new("Move right").on_select(move |_, cx| {
                this.update(cx, |e, cx| e.move_tab(&tabs, &tab, i + 1, cx))
            });
            items.push(if i == 0 { item.divider() } else { item });
        }
        {
            let (this, tab) = (this.clone(), tab.clone());
            items.push(
                MenuItem::new("Delete…")
                    .divider()
                    .danger()
                    .on_select(move |_, cx| {
                        let tab = tab.clone();
                        this.update(cx, |e, cx| e.ask_delete_tab(tab, cx))
                    }),
            );
        }
        self.show_menu(at, Some(tab.name.clone().into()), items, window, cx);
    }

    /// The menu of a tab's colours (`colorMenu`): picking one gives it to each of its pens.
    pub fn open_color_menu(
        &mut self,
        tab: PenTab,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let items = PEN_COLORS
            .iter()
            .map(|&(c, name)| {
                let (this, tab) = (this.clone(), tab.clone());
                let label: String = name[..1].to_uppercase() + &name[1..];
                MenuItem::new(label)
                    .lead(Lead::Swatch(pen_rgb(c).0.into()))
                    .checked(tab.color == c)
                    .on_select(move |_, cx| {
                        this.update(cx, |e, cx| e.change_tab(&tab, json!({"color": name}), cx))
                    })
            })
            .collect();
        self.show_menu(
            at,
            Some(format!("The {} pen's colour", tab.name).into()),
            items,
            window,
            cx,
        );
    }

    /// The inactive pens, to mark one active again and show it.
    pub fn open_inactive_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let tabs = self.tabs();
        let counts = self.counts(&tabs);
        let items = tabs
            .iter()
            .filter(|t| !t.active)
            .map(|t| {
                let (this, tab) = (this.clone(), t.clone());
                MenuItem::new(t.name.clone())
                    .lead(Lead::Icon(Icon::CirclePlay, theme::fg().into()))
                    .after(counts.get(&t.key).copied().unwrap_or(0).to_string())
                    .on_select(move |_, cx| {
                        let tab = tab.clone();
                        this.update(cx, |e, cx| {
                            e.change_tab(&tab, json!({"active": true}), cx);
                            e.pick_tab(tab.key.clone(), cx);
                        })
                    })
            })
            .collect();
        self.show_menu(at, Some("Mark a pen active".into()), items, window, cx);
    }

    /// Asks before deleting a tab's pens, then deletes them; back to All if it was showing.
    pub fn ask_delete_tab(&mut self, tab: PenTab, cx: &mut Context<Self>) {
        let n = self
            .counts(std::slice::from_ref(&tab))
            .get(&tab.key)
            .copied()
            .unwrap_or(0);
        let body = format!(
            "{}{}",
            if n > 0 {
                "Its tasks aren't deleted: they stay on the board, in no pen."
            } else {
                "It has no tasks."
            },
            if tab.pens.iter().any(|p| p.thread_id.is_some()) {
                " Its own thread is deleted with it."
            } else {
                ""
            }
        );
        let this = cx.entity();
        let close = this.clone();
        let client = self.client.clone();
        let opened = self.opened;
        let modal = cx.new(|_| {
            ConfirmModal::new(
                format!("Delete the {} pen?", tab.name),
                vec![body.into()],
                "Delete pen",
                move |window, cx| {
                    let (client, tab, this) = (client.clone(), tab.clone(), this.clone());
                    window.spawn(cx, async move |cx| {
                        let Some(client) = client else {
                            return Err("Not connected to a server".to_string());
                        };
                        let tries =
                            tab.pens.iter().map(|p| {
                                let client = client.clone();
                                let (host, id) = (p.host_id.to_string(), p.id.clone());
                                async move {
                                    client.mutate(&host, "pens.delete", json!({"id": id})).await
                                }
                            });
                        let results = futures::future::join_all(tries).await;
                        if let Some(e) = results.into_iter().find_map(Result::err) {
                            return Err(crate::task::model::error_text(&e).unwrap_or_default());
                        }
                        cx.update(|_, cx| {
                            this.update(cx, |e, cx| {
                                if e.opened == opened && e.pen_tab == tab.key {
                                    e.pick_tab(String::new(), cx);
                                }
                            })
                        })
                        .ok();
                        Ok(())
                    })
                },
                move |_, cx| {
                    close.update(cx, |e, cx| {
                        e.confirm = None;
                        cx.notify();
                    })
                },
            )
            .danger()
        });
        self.confirm = Some(modal);
        cx.notify();
    }
}

/// The picked tasks' pen menu (`PenMenu`): their pens, each "Pen: <name>", New pen…, Out of their pens; picking one
/// lets them go.
pub fn open_picked_pen_menu(
    this: &Entity<Extras>,
    at: gpui::Point<gpui::Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(app) = this.read(cx).app_state() else {
        return;
    };
    let picked: Vec<String> = app.read(cx).picked.iter().cloned().collect();
    let Some(first) = picked
        .iter()
        .find_map(|id| this.read(cx).board.tasks.get(id))
        .cloned()
    else {
        return;
    };
    let items = pen_items(this, &first, &picked, "Pen: ", cx)
        .into_iter()
        .map(|mut i| {
            i.divider = false;
            let select = i.on_select.take();
            let app = app.clone();
            i.on_select(move |window, cx| {
                if let Some(f) = &select {
                    f(window, cx);
                }
                app.update(cx, |a, cx| a.set_picked([], cx));
            })
        })
        .collect();
    let n = picked.len();
    this.update(cx, |e, cx| {
        e.show_menu(
            at,
            Some(format!("Put {n} task{} in a pen", if n == 1 { "" } else { "s" }).into()),
            items,
            window,
            cx,
        )
    });
}

/// The pens' colours, as the server names them (`PEN_COLOR_NAMES`).
pub const PEN_COLORS: [(PenColor, &str); 10] = [
    (PenColor::Blue, "blue"),
    (PenColor::Orange, "orange"),
    (PenColor::Green, "green"),
    (PenColor::Pink, "pink"),
    (PenColor::Violet, "violet"),
    (PenColor::Teal, "teal"),
    (PenColor::Amber, "amber"),
    (PenColor::Red, "red"),
    (PenColor::Lime, "lime"),
    (PenColor::Indigo, "indigo"),
];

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
/// the one picked; the button that makes a pen; the inactive pens, the picked pen's thread and the pens thread. A task
/// dropped on a tab goes into its pen (on All, out of its pen); right-clicked (or clicked again), a pen's tab has its
/// menu.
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
    let profile = e.profile_name().unwrap_or_default();
    // The pens whose own threads are running, and the profile's pens thread.
    let running = |t: &PenTab| {
        t.pens.iter().any(|p| {
            p.thread_id
                .as_deref()
                .and_then(|id| e.board.tasks.get(id))
                .is_some_and(|th| th.running && th.host_id == p.host_id)
        })
    };
    let ids = profile_ids(&e.board, &profile);
    let pens_running = e.board.tasks.values().any(|t| {
        t.task_type == Some(TaskType::Pens)
            && t.running
            && ids.contains(&format!("{}:{}", t.host_id, t.profile_id))
    });

    let tab = |key: &str, label: &str, pen: Option<&PenTab>| {
        let sel = selected == key;
        let title = match pen {
            Some(p) => format!(
                "The {} pen: drop a task here to put it in it; right-click (or click it again) for more",
                p.name
            ),
            None => "Every task: drop one here to take it out of its pen".into(),
        };
        let on_press = {
            let (this, pen) = (this.clone(), pen.cloned());
            crate::parts::Places::long_press(move |at, window, cx| {
                if let Some(p) = pen.clone() {
                    this.update(cx, |e, cx| e.open_tab_menu(p, at, window, cx));
                }
            })
        };
        let (on_click, on_menu, on_drop) = {
            let (a, b, c) = (this.clone(), this.clone(), this.clone());
            let (key, pen) = (key.to_string(), pen.cloned());
            let (pen_b, pen_c) = (pen.clone(), pen.clone());
            let click = move |ev: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                let (key, pen) = (key.clone(), pen.clone());
                a.update(cx, |e, cx| match pen {
                    // The open pen's tab opens its menu, for touch screens, which have no right-click.
                    Some(p) if e.pen_tab == key => e.open_tab_menu(p, ev.position(), window, cx),
                    _ => e.pick_tab(key, cx),
                })
            };
            let menu = move |ev: &gpui::MouseDownEvent, window: &mut Window, cx: &mut App| {
                if let Some(p) = pen_b.clone() {
                    cx.stop_propagation();
                    b.update(cx, |e, cx| e.open_tab_menu(p, ev.position, window, cx));
                }
            };
            let drop = move |d: &crate::board::card::DraggedTask, _: &mut Window, cx: &mut App| {
                let name = pen_c.as_ref().map(|p| p.name.clone());
                c.update(cx, |e, cx| {
                    if let Some(t) = e.board.tasks.get(&d.id).cloned() {
                        e.move_to_pen(vec![t], name, cx);
                    }
                });
            };
            (click, menu, drop)
        };
        tab_frame(format!("pen-tab-{key}"), sel)
            .child(huntaway_a11y::open(
                Node::new(Role::Tab)
                    .key(format!("pen-tab:{key}"))
                    .selected(sel)
                    .title(title.clone()),
            ))
            .tooltip(huntaway_widgets::tooltip::text(title))
            .px(px(10.))
            .text_px(12.5)
            .line_height(px(18.75))
            .when(pen.is_some_and(|p| !p.active), |d| d.italic())
            .drag_over::<crate::board::card::DraggedTask>(|s, _, _, _| {
                s.bg(alpha(theme::accent(), 0.15))
            })
            .on_drop(on_drop)
            .when_some(pen, |d, p| {
                d.child(if running(p) {
                    huntaway_widgets::status::running_dot().into_any_element()
                } else {
                    icon(Icon::Fence, 12., pen_rgb(p.color).0).into_any_element()
                })
            })
            .child(
                div()
                    .max_w(px(200.))
                    .truncate()
                    .child(huntaway_a11y::text(label.to_string())),
            )
            .child(count(n(key)))
            .on_click(on_click)
            .on_mouse_down(gpui::MouseButton::Right, on_menu)
            .child(on_press)
    };
    let view = |key: &str, label: &str, i: Icon, title: &str| {
        let sel = selected == key;
        let pick = {
            let (this, key) = (this.clone(), key.to_string());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                this.update(cx, |e, cx| e.pick_tab(key.clone(), cx));
            }
        };
        tab_frame(format!("pen-view-{}", key.trim()), sel)
            .child(huntaway_a11y::open(
                Node::new(Role::Tab)
                    .key(format!("pen-view:{}", key.trim()))
                    .selected(sel)
                    .title(title.to_string()),
            ))
            .tooltip(huntaway_widgets::tooltip::text(title.to_string()))
            .px(px(8.))
            .text_px(12.)
            .line_height(px(18.))
            .child(icon(i, 12., if sel { theme::fg() } else { theme::muted() }))
            .child(huntaway_a11y::text(label.to_string()))
            .child(count(n(key)))
            .on_click(pick)
    };
    let thread_button = |id: &str, ic: Option<Icon>, label: String, title: String| {
        let mut b = Button::new(SharedString::from(id.to_string()))
            .ghost()
            .small()
            .title(title);
        if let Some(ic) = ic {
            b = b.icon(ic, if ic == Icon::CirclePause { 13. } else { 14. });
        }
        b.when(!narrow || id == "inactive-pens", |b| b.label(label))
    };
    let new_pen = {
        let this = this.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            this.update(cx, |e, cx| e.start_naming(None, vec![], window, cx));
        }
    };

    div()
        .id("pen-tabs")
        .child(huntaway_a11y::open(
            Node::new(Role::TabList).name(format!("{profile}'s pens")),
        ))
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
            d.child(view(
                ACTIVE_VIEW,
                "Active",
                Icon::CirclePlay,
                "Every task in an active pen, in a row for each pen",
            ))
            .child(view(
                INACTIVE_VIEW,
                "Inactive",
                Icon::CirclePause,
                "Every task in an inactive pen, in a row for each pen",
            ))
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
                .child(huntaway_a11y::open(
                    Node::new(Role::Button).name("New pen").title("New pen"),
                ))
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
                    let this = this.clone();
                    d.child(
                        thread_button(
                            "inactive-pens",
                            Some(Icon::CirclePause),
                            format!("{inactive} inactive"),
                            "The inactive pens: pick one to mark it active".into(),
                        )
                        .on_click(move |ev, window, cx| {
                            this.update(cx, |e, cx| e.open_inactive_menu(ev.position(), window, cx))
                        }),
                    )
                })
                .when_some(picked, |d, p| {
                    let this = this.clone();
                    let run = running(&p);
                    let title = format!(
                        "The {} pen's own thread: ask how its tasks are going, add tasks to it, or have it start and chase them",
                        p.name
                    );
                    let label = format!("{} thread", p.name);
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .when(run, |d| d.child(huntaway_widgets::status::running_dot()))
                            .child(
                                thread_button(
                                    "pen-thread",
                                    (!run).then_some(Icon::MessageSquare),
                                    label,
                                    title,
                                )
                                .on_click(move |_, _, cx| {
                                    let p = p.clone();
                                    this.update(cx, |e, cx| e.open_pen_thread(&p, cx))
                                }),
                            ),
                    )
                })
                .child({
                    let this = this.clone();
                    div()
                        .flex()
                        .items_center()
                        .when(pens_running, |d| d.child(huntaway_widgets::status::running_dot()))
                        .child(
                            thread_button(
                                "pens-thread",
                                (!pens_running).then_some(Icon::MessagesSquare),
                                "Pens thread".into(),
                                "The pens thread: tell its agent what you're working on, and it sets up the pens for it".into(),
                            )
                            .on_click(move |_, _, cx| {
                                this.update(cx, |e, cx| e.open_pens_thread(cx))
                            }),
                        )
                }),
        )
        .into_any_element()
}

/// Why a change of pens failed, in a bar of its own (with Dismiss) under the tab bar, or over a board without one.
pub fn error_bar(this: &Entity<Extras>, narrow: bool, cx: &App) -> Option<AnyElement> {
    let err = this.read(cx).error.clone()?;
    let this = this.clone();
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(theme::line())
            .bg(alpha(theme::tw::red_500(), 0.1))
            .px(px(if narrow { 12. } else { 20. }))
            .py(px(6.))
            .text_px(12.5)
            .text_color(theme::tw::red_300())
            .child(div().flex_1().min_w_0().child(huntaway_a11y::text(err)))
            .child(
                div()
                    .id("pen-error-dismiss")
                    .cursor_pointer()
                    .text_color(theme::faint())
                    .hover(|s| s.text_color(theme::fg()))
                    .child(huntaway_a11y::open(huntaway_a11y::button("Dismiss")))
                    .child("Dismiss")
                    .on_click(move |_, _, cx| {
                        this.update(cx, |e, cx| {
                            e.error = None;
                            cx.notify();
                        })
                    }),
            )
            .into_any_element(),
    )
}

/// The label over a card whose task is in a pen (`CardPenLabel`): the pen's name in its colour, on a tab that sits on
/// the card's top edge. Clicking it opens the pen's tab: on a profile's board, there; else on the profile's board.
pub fn card_label(this: &Entity<Extras>, task_id: &str, cx: &App) -> Option<AnyElement> {
    let e = this.read(cx);
    let t = e.board.tasks.get(task_id)?;
    let label = pen_label(&e.board, &t.host_id, t)?;
    let (text, bg, border) = pen_style(label.color, 16.);
    let key = label.key.clone();
    let profile = profile_of_pen(&e.board, &t.host_id, t);
    let this = this.clone();
    let color = {
        let c: Rgba = text.into();
        format!(
            "color:rgb({}, {}, {})",
            (c.r * 255.).round(),
            (c.g * 255.).round(),
            (c.b * 255.).round()
        )
    };
    Some(
        div()
            .id(SharedString::from(format!("pen-label-{task_id}")))
            .child(huntaway_a11y::open(
                Node::new(Role::Button)
                    .title(format!("In the {} pen: click to open its tab", label.name))
                    .attr("data-pen-label", label.name.clone())
                    .attr("style", color),
            ))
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
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(text)
            .cursor_pointer()
            .child(icon(Icon::Fence, 10., text))
            .child(div().truncate().child(huntaway_a11y::text(label.name)))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                this.update(cx, |e, cx| {
                    if e.on_profile_board() {
                        e.pick_tab(key.clone(), cx);
                    } else if let (Some(profile), Some(app)) = (profile.clone(), e.app_state()) {
                        // Open on the profile's board, on the pen's tab.
                        e.save_tab(&profile, &key, cx);
                        app.update(cx, |a, cx| {
                            a.go(&huntaway_client::route::Route::Profile { profile }, cx)
                        });
                    }
                });
            })
            .into_any_element(),
    )
}

/// The name of the profile of the pen a task is in.
fn profile_of_pen(board: &Board, host: &str, t: &Task) -> Option<String> {
    let pen_id = t.pen_id.as_deref()?;
    let pen = board
        .pens
        .iter()
        .find(|p| &*p.host_id == host && p.id == pen_id)?;
    board
        .profiles
        .iter()
        .find(|x| x.host_id == pen.host_id && x.id == pen.profile_id)
        .map(|x| x.name.clone())
}

/// The tabs of the profile a task is in (`tabsFor`).
fn tabs_for(board: &Board, t: &HostItem<Task>) -> Vec<PenTab> {
    let Some(name) = board
        .profiles
        .iter()
        .find(|p| p.host_id == t.host_id && p.id == t.profile_id)
        .map(|p| p.name.clone())
    else {
        return vec![];
    };
    pen_tabs(
        &board.pens,
        &profile_ids(board, &name),
        board.local_host_id.as_deref(),
    )
}

/// The items that move a task into one of its profile's pens (the active ones, and the one it's in), out of its pen,
/// or into a new one: all the `picked` tasks if it's one of several, else just it (`penItems`). `prefix` goes before
/// each pen's name ("Pen: " in the picked tasks' menu).
pub fn pen_items(
    this: &Entity<Extras>,
    task: &crate::model::HTask,
    picked: &[String],
    prefix: &str,
    cx: &App,
) -> Vec<MenuItem> {
    if !can_pen(task) {
        return vec![];
    }
    let e = this.read(cx);
    let among = picked.len() > 1 && picked.iter().any(|id| *id == task.id);
    let targets: Vec<T> = if among {
        picked
            .iter()
            .filter_map(|id| e.board.tasks.get(id).cloned())
            .collect()
    } else {
        vec![task.clone()]
    };
    let suffix = if among {
        format!(" ({} picked)", targets.len())
    } else {
        String::new()
    };
    let tabs = tabs_for(&e.board, task);
    let current = tabs
        .iter()
        .find(|tab| in_tab(tab, &task.host_id, task))
        .cloned();
    let mut items: Vec<MenuItem> = tabs
        .iter()
        .filter(|t| t.active || Some(&t.key) == current.as_ref().map(|c| &c.key))
        .enumerate()
        .map(|(i, t)| {
            let (this, targets, name) = (this.clone(), targets.clone(), t.name.clone());
            let item = MenuItem::new(format!("{prefix}{}{suffix}", t.name))
                .lead(Lead::Icon(Icon::Fence, pen_rgb(t.color).0.into()))
                .checked(!among && Some(&t.key) == current.as_ref().map(|c| &c.key))
                .on_select(move |_, cx| {
                    let (targets, name) = (targets.clone(), name.clone());
                    this.update(cx, |e, cx| e.move_to_pen(targets, Some(name), cx))
                });
            if i == 0 { item.divider() } else { item }
        })
        .collect();
    {
        let (this, targets) = (this.clone(), targets.clone());
        let item = MenuItem::new(format!("New pen…{suffix}")).on_select(move |window, cx| {
            let targets = targets.clone();
            this.update(cx, |e, cx| e.start_naming(None, targets, window, cx))
        });
        items.push(if items.is_empty() {
            item.divider()
        } else {
            item
        });
    }
    let any_in = if among {
        targets.iter().any(|t| t.pen_id.is_some())
    } else {
        current.is_some()
    };
    if any_in {
        let label = if among {
            "their pens".to_string()
        } else {
            current
                .as_ref()
                .map_or("its pen".into(), |c| c.name.clone())
        };
        let (this, targets) = (this.clone(), targets.clone());
        items.push(
            MenuItem::new(format!("Out of {label}{suffix}")).on_select(move |_, cx| {
                let targets = targets.clone();
                this.update(cx, |e, cx| e.move_to_pen(targets, None, cx))
            }),
        );
    }
    items
}

/// The card menu's Pen submenu for `task` (Pens.tsx's `penMenu`): its pens, New pen…, Out of its pen; for the picked
/// tasks when `task` is one of them.
pub fn card_menu(
    this: &Entity<Extras>,
    task: &crate::model::HTask,
    picked: &[String],
    cx: &App,
) -> Vec<MenuItem> {
    let mut items = pen_items(this, task, picked, "", cx);
    // Only New pen… keeps a line above it in the submenu.
    for (n, i) in items.iter_mut().enumerate() {
        i.divider = n > 0 && i.label.starts_with("New pen");
    }
    items
}

/// The pen being named: a new one, or `renaming` one.
pub struct Naming {
    pub renaming: Option<PenTab>,
    /// The tasks a new pen of the name takes (a card's or the picked ones' New pen…).
    pub tasks: Vec<crate::stacks::T>,
    pub input: Entity<TextInput>,
    pub busy: bool,
    pub error: Option<String>,
}

/// The dialog that names a pen (`PenNameModal`), to make one or rename one.
pub fn name_modal(this: &Entity<Extras>, cx: &App) -> Option<AnyElement> {
    let e = this.read(cx);
    let naming = e.naming.as_ref()?;
    let title = match (&naming.renaming, naming.tasks.len()) {
        (Some(t), _) => format!("Rename the {} pen", t.name),
        (None, 0) => "New pen".into(),
        (None, 1) => "Put the task in a new pen".into(),
        (None, n) => format!("Put {n} tasks in a new pen"),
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

    #[test]
    fn what_cannot_go_in_a_pen_is_named() {
        let made = |title: &str, task_type: Option<&str>| HostItem {
            host_id: Arc::from("a"),
            item: Arc::new(crate::task::model::tests::task(
                json!({"title": title, "task_type": task_type}),
            )),
        };
        assert_eq!(left_off(&[made("One", None)]), None);
        assert_eq!(
            left_off(&[
                made("One", None),
                made("Two", Some("routine")),
                made("Three", Some("pen"))
            ])
            .as_deref(),
            Some("Two, Three isn't on this tab: its host has no pens")
        );
    }
}

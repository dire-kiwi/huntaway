//! ContextMenu.tsx: a menu at the cursor (for a right-click, or under a button: a dropdown), kept on screen. The arrow
//! keys, Home and End move between its items, Enter or Space picks one; an item with `items` opens a menu of them beside
//! it (on hover a moment later, a click, or ArrowRight; ArrowLeft goes back), or under it in place in the narrow layout.
//! Pressing outside it, Escape or Tab closes it ([`MenuClosed`]).
//!
//! Open one with [`ContextMenu::new`] and draw it with [`ContextMenu::overlay`]; it emits [`MenuClosed`] once it's to go.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Anchor, AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, Pixels, Point, Render, SharedString, Task, Window, div, prelude::*, px,
};

use crate::a11y::{A11yExt as _, Node, Role};
use crate::popover::{Measured, float, float_at};
use crate::text::TextStyles;
use crate::theme::{self, tw, white};
use crate::{Icon, icon};

pub type OnSelect = Rc<dyn Fn(&mut Window, &mut App)>;

/// A menu's item. `divider` puts a line above it; `danger` shows it in red; `items` makes it open a menu of them.
#[derive(Clone, Default)]
pub struct MenuItem {
    pub label: SharedString,
    pub checked: bool,
    pub divider: bool,
    pub danger: bool,
    /// A column's icon before the label (a move's status, `<StatusIcon size={13} />`).
    pub status: Option<crate::Status>,
    pub items: Option<Vec<MenuItem>>,
    pub on_select: Option<OnSelect>,
    /// What goes before the label (a pen's fence in its colour, a colour's swatch), and a faint count after it.
    pub lead: Option<Lead>,
    pub after: Option<SharedString>,
    /// More about it, under its label ([`MenuItem::hint`]).
    pub hint: Option<SharedString>,
}

/// What a menu item has before its label.
#[derive(Clone)]
pub enum Lead {
    /// An icon in a colour (`<Fence size={13} style={{ color }} />`).
    Icon(Icon, gpui::Hsla),
    /// A round swatch of a colour (`h-3 w-3 rounded-full`).
    Swatch(gpui::Hsla),
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            ..Default::default()
        }
    }
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    pub fn divider(mut self) -> Self {
        self.divider = true;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn status(mut self, status: crate::Status) -> Self {
        self.status = Some(status);
        self
    }
    pub fn submenu(mut self, items: Vec<MenuItem>) -> Self {
        self.items = Some(items);
        self
    }
    pub fn on_select(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(f));
        self
    }
    /// More about the item, small and faint under its label, in lines of 256px.
    pub fn hint(mut self, text: impl Into<SharedString>) -> Self {
        self.hint = Some(text.into());
        self
    }
    pub fn lead(mut self, lead: Lead) -> Self {
        self.lead = Some(lead);
        self
    }
    /// A faint word after the label (a pen's count).
    pub fn after(mut self, text: impl Into<SharedString>) -> Self {
        self.after = Some(text.into());
        self
    }
}

/// The root menu's node's key, which its submenus' nodes are in.
const MENU_KEY: &str = "context-menu";

/// The menu is to close: an item was picked, or it was dismissed.
pub struct MenuClosed;

/// One menu's place in the tree of open menus: its items, the focused one, the one whose submenu is open.
struct Level {
    items: Vec<MenuItem>,
    focused: Option<usize>,
    open: Option<usize>,
    /// Where each item is, for its submenu.
    rows: Vec<Measured>,
    /// Where this menu's panel is, for a press on it not to count as one outside the root.
    panel: Measured,
}

impl Level {
    fn new(items: Vec<MenuItem>, focus_first: bool) -> Self {
        let first = items
            .iter()
            .position(|i| i.checked)
            .or((!items.is_empty()).then_some(0));
        let rows = items.iter().map(|_| Measured::default()).collect();
        Self {
            items,
            focused: if focus_first { first } else { None },
            open: None,
            rows,
            panel: Measured::default(),
        }
    }
}

pub struct ContextMenu {
    at: Point<Pixels>,
    title: Option<SharedString>,
    /// The root menu and the submenus open from it, in order.
    levels: Vec<Level>,
    focus: FocusHandle,
    /// Opens (or closes) a submenu a moment after the pointer moves onto an item.
    pending: Option<Task<()>>,
    hovered: Option<(usize, usize)>,
}

impl EventEmitter<MenuClosed> for ContextMenu {}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ContextMenu {
    /// A menu at `at` (a window position) of `items`, with the focus on its checked item, else its first.
    pub fn new(
        at: Point<Pixels>,
        title: Option<SharedString>,
        items: Vec<MenuItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            at,
            title,
            levels: vec![Level::new(items, true)],
            focus,
            pending: None,
            hovered: None,
        }
    }

    /// Opens the submenu of the root's item `item` (for the gallery), with the focus in it as from the keyboard.
    pub fn open_submenu(&mut self, item: usize, cx: &mut Context<Self>) {
        self.open(0, item, true, cx);
    }

    /// The menu, floated over everything: render this where the menu belongs.
    pub fn overlay(menu: &gpui::Entity<Self>, cx: &App) -> impl IntoElement {
        float_at(menu.read(cx).at, 5, menu.clone())
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(MenuClosed);
    }

    /// Opens level `level`'s item `item`'s submenu, closing any deeper.
    fn open(&mut self, level: usize, item: usize, focus_first: bool, cx: &mut Context<Self>) {
        let Some(sub) = self.levels[level]
            .items
            .get(item)
            .and_then(|i| i.items.clone())
        else {
            return;
        };
        self.levels.truncate(level + 1);
        self.levels[level].open = Some(item);
        self.levels.push(Level::new(sub, focus_first));
        cx.notify();
    }

    fn close_from(&mut self, level: usize, cx: &mut Context<Self>) {
        self.levels.truncate(level + 1);
        self.levels[level].open = None;
        cx.notify();
    }

    /// The level the keyboard is in: the deepest with a focused item.
    fn focused_level(&self) -> usize {
        self.levels
            .iter()
            .rposition(|l| l.focused.is_some())
            .unwrap_or(0)
    }

    fn pick(
        &mut self,
        level: usize,
        item: usize,
        from_keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(it) = self.levels[level].items.get(item).cloned() else {
            return;
        };
        if it.items.is_some() {
            let narrow = crate::narrow(window);
            if narrow && self.levels[level].open == Some(item) {
                self.close_from(level, cx);
            } else {
                self.open(level, item, from_keyboard, cx);
            }
            return;
        }
        self.close(cx);
        if let Some(f) = it.on_select {
            f(window, cx);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = e.keystroke.key.as_str();
        if matches!(key, "escape" | "tab") {
            cx.stop_propagation();
            self.close(cx);
            return;
        }
        let level = self.focused_level();
        let n = self.levels[level].items.len();
        if n == 0 {
            return;
        }
        let i = self.levels[level].focused;
        let next = match key {
            "down" => Some(i.map_or(0, |i| (i + 1) % n)),
            "up" => Some(i.map_or(n - 1, |i| (i + n - 1) % n)),
            "home" => Some(0),
            "end" => Some(n - 1),
            _ => None,
        };
        if let Some(next) = next {
            cx.stop_propagation();
            self.levels[level].focused = Some(next);
            cx.notify();
            return;
        }
        let narrow = crate::narrow(window);
        match key {
            "right" if !narrow => {
                if let Some(i) = i
                    && self.levels[level].items[i].items.is_some()
                {
                    cx.stop_propagation();
                    self.open(level, i, true, cx);
                }
            }
            "left" if level > 0 => {
                cx.stop_propagation();
                self.close_from(level - 1, cx);
            }
            "enter" | "space" => {
                if let Some(i) = i {
                    cx.stop_propagation();
                    self.pick(level, i, true, window, cx);
                }
            }
            _ => {}
        }
    }

    fn hover(&mut self, level: usize, item: Option<usize>, cx: &mut Context<Self>) {
        self.hovered = item.map(|i| (level, i));
        cx.notify();
        if self.levels[level].open == item {
            self.pending = None;
            return;
        }
        let has_sub = item.is_some_and(|i| self.levels[level].items[i].items.is_some());
        self.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            this.update(cx, |this, cx| {
                if level < this.levels.len() {
                    match item {
                        Some(i) if has_sub => this.open(level, i, false, cx),
                        _ if this.levels[level].open.is_some() => this.close_from(level, cx),
                        _ => {}
                    }
                }
            })
            .ok();
        }));
    }

    fn render_items(
        &self,
        level: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let narrow = crate::narrow(window);
        let l = &self.levels[level];
        let mut out = Vec::new();
        // Where each row is in Chromium, from the menu's top (its border and padding, and its title's 27.25), to give
        // each the height and padding Chromium's snapping gives it (text::chromium_rows).
        let pad = if narrow { 10. } else { 6. };
        let mut y = 5.
            + if level == 0 && self.title.is_some() {
                27.25
            } else {
                0.
            };
        for (place, item) in l.items.iter().enumerate() {
            if item.divider && place > 0 {
                y += 9.;
                out.push(
                    div()
                        .id(("divider", place))
                        .role(gpui::Role::Splitter)
                        .mx(px(4.))
                        .my(px(4.))
                        .h(px(1.))
                        .bg(theme::line())
                        .into_any_element(),
                );
            }
            let lit = l.focused == Some(place)
                || self.hovered == Some((level, place))
                || (item.items.is_some() && l.open == Some(place));
            let row = l.rows[place].clone();
            let mark = div()
                .flex()
                .flex_none()
                .items_center()
                .w(px(14.))
                .h(px(19.))
                .when(item.checked, |d| {
                    d.child(icon(Icon::Check, 14., theme::accent()))
                });
            let (height, text_top) =
                crate::text::chromium_rows(1, y, 19.5 + 2. * pad, pad, 13., 1.5)[0];
            y += 19.5 + 2. * pad;
            let el = div()
                .id(SharedString::from(format!("menu-{level}-{place}")))
                .relative()
                .flex()
                .w_full()
                .items_start()
                .gap(px(8.))
                .rounded(px(6.))
                .px(px(8.))
                .h(px(height))
                .pt(px(text_top))
                .text_px(13.)
                .leading(1.5)
                .text_color(if item.danger {
                    tw::red_400()
                } else {
                    theme::fg()
                })
                .when(lit, |d| d.bg(white(0.05)))
                .role(if item.items.is_some() {
                    gpui::Role::MenuItem
                } else {
                    gpui::Role::MenuItemRadio
                })
                .child(row.measure())
                .child(mark)
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if narrow {
                        return;
                    }
                    if *hovered {
                        this.hover(level, Some(place), cx);
                    } else if this.hovered == Some((level, place)) {
                        this.hovered = None;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    this.pick(level, place, e.is_keyboard(), window, cx)
                }));
            let node = if item.items.is_some() {
                Node::new(Role::MenuItem).expanded(l.open == Some(place))
            } else {
                Node::new(Role::MenuItemRadio).checked(item.checked)
            }
            .focused(l.focused == Some(place) && self.focused_level() == level);
            let lead = item.lead.clone().map(|l| {
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(19.5))
                    .child(match l {
                        Lead::Icon(i, c) => icon(i, 13., c).into_any_element(),
                        Lead::Swatch(c) => {
                            div().size(px(12.)).rounded_full().bg(c).into_any_element()
                        }
                    })
            });
            let label = match item.status {
                _ if lead.is_some() || item.after.is_some() => div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .children(lead)
                    .child(crate::a11y::text(item.label.clone()))
                    .children(
                        item.after
                            .clone()
                            .map(|a| div().text_color(theme::faint()).child(crate::a11y::text(a))),
                    )
                    .into_any_element(),
                Some(s) => div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(19.5))
                            .child(crate::status::status_icon(s, 13)),
                    )
                    .child(crate::a11y::text(item.label.clone()))
                    .into_any_element(),
                None => crate::a11y::text(item.label.clone()).into_any_element(),
            };
            let label = match item.hint.clone() {
                Some(hint) => div()
                    .flex()
                    .flex_col()
                    .child(label)
                    .child(
                        div()
                            .max_w(px(256.))
                            .when(item.status.is_some(), |d| d.pl(px(21.)))
                            .text_size(px(11.5))
                            .line_height(px(17.25))
                            .text_color(theme::faint())
                            .child(crate::a11y::text(hint)),
                    )
                    .into_any_element(),
                None => label,
            };
            let el = match &item.items {
                None => el.child(label),
                Some(_) => el
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(crate::a11y::text(item.label.clone())),
                    )
                    .child(div().flex().items_center().h(px(19.)).child(icon(
                        if narrow && l.open == Some(place) {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        13.,
                        theme::faint(),
                    ))),
            };
            out.push(el.a11y(node).into_any_element());
            // A submenu under its item, in place, in the narrow layout.
            if narrow && l.open == Some(place) && level + 1 < self.levels.len() {
                out.push(
                    div()
                        .ml(px(12.))
                        .border_l_1()
                        .border_color(theme::line())
                        .pl(px(4.))
                        .children(self.render_items(level + 1, window, cx))
                        .into_any_element(),
                );
            }
        }
        out
    }
}

/// A menu's panel: `min-w-44 rounded-lg border border-line bg-panel p-1 shadow-2xl shadow-black/50`, at most the
/// window's height less 8px, scrolling past that.
fn panel(window: &Window) -> Div {
    crate::popover::menu_panel()
        .min_w(px(176.))
        .max_h(window.viewport_size().height - px(8.))
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = crate::narrow(window);
        let title = self.title.clone().map(|t| {
            div()
                .px(px(8.))
                .pt(px(4.))
                .pb(px(6.))
                .text_px(11.5)
                .leading(1.5)
                .text_color(theme::faint())
                .child(crate::a11y::text(t))
        });
        let root = panel(window)
            .id("context-menu")
            .relative()
            .role(gpui::Role::Menu)
            .occlude()
            .overflow_y_scroll()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                // Not a press on one of its submenus.
                let in_sub = this
                    .levels
                    .iter()
                    .skip(1)
                    .any(|l| l.panel.get().is_some_and(|b| b.contains(&e.position)));
                if !in_sub {
                    this.close(cx)
                }
            }))
            .child(self.levels[0].panel.measure())
            .children(title)
            .children(self.render_items(0, window, cx));
        // Each open submenu beside its item: on its right, or its left where that doesn't fit; 5px above it.
        let mut subs = Vec::new();
        if !narrow {
            for level in 0..self.levels.len().saturating_sub(1) {
                let Some(open) = self.levels[level].open else {
                    continue;
                };
                let Some(row) = self.levels[level].rows[open].get() else {
                    continue;
                };
                subs.push(float(
                    row,
                    Anchor::TopRight,
                    Anchor::TopLeft,
                    (6., -5.),
                    4.,
                    6 + level,
                    panel(window)
                        .id(("submenu", level))
                        .relative()
                        .child(self.levels[level + 1].panel.measure())
                        .role(gpui::Role::Menu)
                        .occlude()
                        .overflow_y_scroll()
                        .on_hover(cx.listener(move |this, hovered: &bool, _, _| {
                            // Moving onto the submenu keeps it open.
                            if *hovered {
                                this.pending = None;
                            }
                        }))
                        .children(self.render_items(level + 1, window, cx))
                        .a11y(Node::new(Role::Menu).within(MENU_KEY)),
                ));
            }
        }
        div()
            .child(root.a11y(Node::new(Role::Menu).key(MENU_KEY)))
            .children(subs)
    }
}

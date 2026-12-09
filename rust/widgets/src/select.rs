//! Select.tsx: a select drawn by the page rather than the browser. A button that shows the picked option (as wide as
//! the widest) opens a list of them under it, or above it when there's no room under. The keyboard's focus stays on
//! the button while the list is open: the arrow keys, Home and End move through the options, Enter or Space picks
//! one, typing an option's first letters finds it, and Escape, Tab, a press elsewhere or the focus leaving closes it.
//! `on_change` gets the picked value, only when it changes. A value no option has shows the first.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Anchor, App, Context, ElementId, FocusHandle, IntoElement, KeyDownEvent, RenderOnce,
    SharedString, StyleRefinement, Styled, Window, div, prelude::*, px,
};
use web_time::Instant;

use crate::a11y::{A11yExt as _, Node, Role};
use crate::popover::{Measured, float, menu_panel};
use crate::text::TextStyles;
use crate::theme::{self, white};
use crate::{Icon, icon};

/// How far the list stays from the window's edges, and from its button.
const EDGE: f32 = 8.;
const GAP: f32 = 4.;
/// The tallest the list grows before it scrolls.
const MAX_HEIGHT: f32 = 360.;
/// How long after a key press the next one still adds to the text being typed to find an option.
const TYPEAHEAD: Duration = Duration::from_millis(700);

/// An `<option>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectOption {
    pub value: SharedString,
    pub label: SharedString,
    pub disabled: bool,
}

impl SelectOption {
    pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            disabled: false,
        }
    }
    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }
}

/// The next option from `from` in direction `dir` that can be picked, or `from` when there's none.
fn step(options: &[SelectOption], from: isize, dir: isize) -> isize {
    let mut i = from + dir;
    while i >= 0 && (i as usize) < options.len() {
        if !options[i as usize].disabled {
            return i;
        }
        i += dir;
    }
    from
}

/// What a select keeps between frames.
pub struct SelectState {
    pub open: bool,
    /// The highlighted option, by its value: the options can change while the list is open.
    highlighted: Option<SharedString>,
    typed: String,
    typed_at: Option<Instant>,
    focus: FocusHandle,
    button: Measured,
    /// Focused by the page, before any input: Chromium shows `:focus-visible` then, as for the keyboard.
    focused_by_page: bool,
}

impl SelectState {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        cx.on_blur(&focus, window, |this, _, cx| {
            this.open = false;
            cx.notify();
        })
        .detach();
        Self {
            open: false,
            highlighted: None,
            typed: String::new(),
            typed_at: None,
            focus,
            button: Measured::default(),
            focused_by_page: false,
        }
    }

    /// The highlighted option's place: the kept one, else the picked one, else the first that can be picked.
    fn active(&self, options: &[SelectOption], picked: Option<usize>) -> isize {
        if let Some(i) = self
            .highlighted
            .as_ref()
            .and_then(|h| options.iter().position(|o| &o.value == h && !o.disabled))
        {
            return i as isize;
        }
        match picked {
            Some(p) if !options[p].disabled => p as isize,
            _ => step(options, -1, 1),
        }
    }

    /// The option a key typed now picks, with the keys typed just before it: the next one starting with a letter
    /// pressed again and again, else the first from `from` that starts with the text.
    fn find(
        &mut self,
        key: &str,
        from: usize,
        options: &[SelectOption],
        now: Instant,
    ) -> Option<usize> {
        let fresh = self
            .typed_at
            .is_none_or(|at| now.duration_since(at) > TYPEAHEAD);
        if fresh {
            self.typed = key.to_lowercase();
        } else {
            self.typed += &key.to_lowercase();
        }
        self.typed_at = Some(now);
        let first = self.typed.chars().next()?;
        let again = self.typed.chars().all(|c| c == first);
        let n = options.len();
        let order: Vec<usize> = (0..n)
            .map(|i| (from + usize::from(again) + i) % n)
            .collect();
        let matches = |i: usize, text: &str| {
            !options[i].disabled && options[i].label.trim().to_lowercase().starts_with(text)
        };
        order
            .iter()
            .copied()
            .find(|&i| matches(i, &self.typed))
            .or_else(|| {
                again
                    .then(|| {
                        order
                            .iter()
                            .copied()
                            .find(|&i| matches(i, &first.to_string()))
                    })
                    .flatten()
            })
    }

    /// Whether a key is typed text: a Space only right after other keys, as it otherwise opens the list or picks.
    fn typing(&self, e: &KeyDownEvent, now: Instant) -> bool {
        let Some(c) = e.keystroke.key_char.as_deref() else {
            return false;
        };
        c.chars().count() == 1
            && !c.chars().any(char::is_control)
            && (c != " "
                || self
                    .typed_at
                    .is_some_and(|at| now.duration_since(at) <= TYPEAHEAD))
    }
}

type OnChange = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// A select of `options` showing `value`.
#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    value: SharedString,
    options: Vec<SelectOption>,
    on_change: Option<OnChange>,
    disabled: bool,
    open: bool,
    aria_label: Option<SharedString>,
    /// Its `title` (what it picks, where its own text is the option shown).
    title: Option<SharedString>,
    style: StyleRefinement,
}

impl Select {
    pub fn new(
        id: impl Into<ElementId>,
        value: impl Into<SharedString>,
        options: Vec<SelectOption>,
    ) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
            options,
            on_change: None,
            disabled: false,
            open: false,
            aria_label: None,
            title: None,
            style: StyleRefinement::default(),
        }
    }
    pub fn on_change(mut self, f: impl Fn(&SharedString, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }
    /// Its `title`, as the React `Select`'s.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
    /// Opens with its list open and the focus on it, as a click does (for the gallery).
    pub fn opened(mut self) -> Self {
        self.open = true;
        self
    }
}

impl Styled for Select {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let opened = self.open;
        let state = window.use_keyed_state(self.id.clone(), cx, move |window, cx| {
            let mut s = SelectState::new(window, cx);
            if opened {
                s.open = true;
                s.focused_by_page = true;
                window.focus(&s.focus, cx);
            }
            s
        });
        let options: Rc<Vec<SelectOption>> = Rc::new(self.options);
        let picked = options.iter().position(|o| o.value == self.value);
        let shown = picked.or((!options.is_empty()).then_some(0));
        let s = state.read(cx);
        let open = s.open && !self.disabled;
        let active = s.active(&options, picked);
        let focus = s.focus.clone();
        let target = s.button.get();
        // `focus-visible:border-accent/60`.
        let ring =
            s.focus.is_focused(window) && (window.last_input_was_keyboard() || s.focused_by_page);
        let on_change = self.on_change.clone();
        let value = self.value.clone();
        // Its border's width, for where the list goes.
        let border = match self.style.border_widths.top {
            Some(gpui::AbsoluteLength::Pixels(w)) => f32::from(w),
            _ => 0.,
        };
        // The chevron is the button's text colour at 60% (`opacity-60` on `currentColor`).
        let chevron = self.style.text.color.unwrap_or_else(|| theme::fg().into());

        // Picks option `i`: `on_change` with its value, if it can be picked and isn't the value already.
        let choose = {
            let options = options.clone();
            let on_change = on_change.clone();
            let value = value.clone();
            Rc::new(move |i: usize, window: &mut Window, cx: &mut App| {
                if let Some(o) = options.get(i)
                    && !o.disabled
                    && o.value != value
                    && let Some(f) = &on_change
                {
                    f(&o.value, window, cx);
                }
            })
        };

        let on_key = {
            let state = state.clone();
            let options = options.clone();
            let choose = choose.clone();
            move |e: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                let m = &e.keystroke.modifiers;
                if m.control || m.platform {
                    return;
                }
                let now = Instant::now();
                let key = e.keystroke.key.as_str();
                let open = state.read(cx).open;
                if !open {
                    let typing = state.read(cx).typing(e, now);
                    if matches!(key, "down" | "up" | "enter" | "space") && !typing {
                        cx.stop_propagation();
                        state.update(cx, |s, cx| {
                            s.highlighted = None;
                            s.open = true;
                            cx.notify();
                        });
                    } else if typing && !m.alt {
                        cx.stop_propagation();
                        let c = e.keystroke.key_char.clone().unwrap_or_default();
                        let from = picked.unwrap_or(0);
                        if let Some(i) = state.update(cx, |s, _| s.find(&c, from, &options, now)) {
                            choose(i, window, cx);
                        }
                    }
                    return;
                }
                let active = state.read(cx).active(&options, picked);
                let to = match key {
                    "down" => Some(step(&options, active, 1)),
                    "up" => Some(step(&options, active, -1)),
                    "home" => Some(step(&options, -1, 1)),
                    "end" => Some(step(&options, options.len() as isize, -1)),
                    _ => None,
                };
                let typing = state.read(cx).typing(e, now);
                if let Some(to) = to {
                    cx.stop_propagation();
                    let v = options.get(to as usize).map(|o| o.value.clone());
                    state.update(cx, |s, cx| {
                        s.highlighted = v;
                        cx.notify();
                    });
                } else if typing {
                    cx.stop_propagation();
                    let c = e.keystroke.key_char.clone().unwrap_or_default();
                    let from = active.max(0) as usize;
                    state.update(cx, |s, cx| {
                        if let Some(i) = s.find(&c, from, &options, now) {
                            s.highlighted = Some(options[i].value.clone());
                            cx.notify();
                        }
                    });
                } else if matches!(key, "enter" | "space") {
                    cx.stop_propagation();
                    if active >= 0 {
                        choose(active as usize, window, cx);
                    }
                    state.update(cx, |s, cx| {
                        s.open = false;
                        cx.notify();
                    });
                } else if key == "escape" {
                    // Closes the list and nothing else: not the dialog it's in.
                    cx.stop_propagation();
                    state.update(cx, |s, cx| {
                        s.open = false;
                        cx.notify();
                    });
                } else if key == "tab" {
                    state.update(cx, |s, cx| {
                        s.open = false;
                        cx.notify();
                    });
                }
            }
        };

        let list_id = format!("{}-list", self.id);
        // Its mirror has the page's focus while it has GPUI's (after a pick, or Escape), so Tab goes on from it.
        let mut node = Node::new(Role::ComboBox)
            .focus(&focus)
            .expanded(open)
            .disabled(self.disabled)
            .attr("aria-haspopup", "listbox")
            .attr(
                "data-value",
                shown.map(|i| options[i].value.clone()).unwrap_or_default(),
            );
        if open {
            node = node.attr("aria-controls", list_id.clone());
            if active >= 0 {
                node = node.attr("aria-activedescendant", format!("{list_id}-{active}"));
            }
        }
        if let Some(t) = &self.title {
            node = node.title(t.clone());
        }
        if let Some(l) = &self.aria_label {
            node = node.name(l.clone());
        }
        if let Some(t) = &self.title {
            node = node.title(t.clone());
        }
        let mut button = div()
            .id(self.id.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .role(gpui::Role::ComboBox)
            .aria_expanded(open)
            .when_some(self.aria_label, |d, l| d.aria_label(l))
            .when(self.disabled, |d| d.opacity(0.6))
            .child(state.read(cx).button.measure_bordered(border))
            .child(
                // The picked option's label over every option's, unseen, so the button is as wide as the widest.
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(crate::a11y::text(
                        shown.map(|i| options[i].label.clone()).unwrap_or_default(),
                    )))
                    // As the React page's `<span data-text>`s: no text of their own (a check reads the button's as
                    // the picked label alone).
                    .children(options.iter().map(|o| {
                        div()
                            .h_0()
                            .overflow_hidden()
                            .child(o.label.clone())
                            .a11y(Node::new(Role::Text).attr("data-text", o.label.clone()))
                    })),
            )
            .child(icon(Icon::ChevronDown, 13., theme::alpha(chevron, 0.6)));
        button.style().refine(&self.style);
        let button = button.when(ring, |b| b.border_color(theme::alpha(theme::accent(), 0.6)));
        let button = if self.disabled {
            button
        } else {
            button.track_focus(&focus).on_key_down(on_key).on_click({
                let state = state.clone();
                move |_, window, cx| {
                    let focus = state.read(cx).focus.clone();
                    window.focus(&focus, cx);
                    state.update(cx, |s, cx| {
                        s.focused_by_page = false;
                        s.highlighted = None;
                        s.open = !s.open;
                        cx.notify();
                    })
                }
            })
        };

        let list = target.filter(|_| open).map(|b| {
            let viewport = window.viewport_size();
            let below = f32::from(viewport.height) - f32::from(b.bottom()) - GAP - EDGE;
            let above = f32::from(b.top()) - GAP - EDGE;
            let max_height = MAX_HEIGHT.min(below.max(above));
            let close = state.clone();
            // `py-1.5` (`py-2.5` in the narrow layout) round a line of 19.5, under the list's border and padding.
            let pad = if crate::narrow(window) { 10. } else { 6. };
            let rows =
                crate::text::chromium_rows(options.len(), 5., 19.5 + 2. * pad, pad, 13., 1.5);
            float(
                b,
                Anchor::BottomLeft,
                Anchor::TopLeft,
                (0., GAP),
                EDGE,
                4,
                menu_panel()
                    .id("select-list")
                    .role(gpui::Role::ListBox)
                    .occlude()
                    .min_w(b.size.width)
                    .max_h(px(max_height))
                    .overflow_y_scroll()
                    .on_mouse_down_out(move |e, _, cx| {
                        if !b.contains(&e.position) {
                            close.update(cx, |s, cx| {
                                s.open = false;
                                cx.notify();
                            })
                        }
                    })
                    .children(options.iter().zip(rows).enumerate().map(
                        |(i, (o, (height, pad)))| {
                            let hover = state.clone();
                            let pick = state.clone();
                            let choose = choose.clone();
                            let value = o.value.clone();
                            let disabled = o.disabled;
                            div()
                                .id(("option", i))
                                .role(gpui::Role::ListBoxOption)
                                .aria_selected(Some(i) == picked)
                                .flex()
                                .items_start()
                                .gap(px(8.))
                                .whitespace_nowrap()
                                .rounded(px(6.))
                                .px(px(8.))
                                .h(px(height))
                                .pt(px(pad))
                                .text_px(13.)
                                .leading(1.5)
                                .map(|d| {
                                    if disabled {
                                        d.text_color(theme::faint())
                                    } else if i as isize == active {
                                        d.bg(white(0.08))
                                    } else {
                                        d
                                    }
                                })
                                .on_mouse_move(move |_, _, cx| {
                                    if disabled {
                                        return;
                                    }
                                    let value = value.clone();
                                    hover.update(cx, |s, cx| {
                                        if s.highlighted.as_ref() != Some(&value) {
                                            s.highlighted = Some(value);
                                            cx.notify();
                                        }
                                    })
                                })
                                .on_click(move |_, window, cx| {
                                    if disabled {
                                        return;
                                    }
                                    choose(i, window, cx);
                                    pick.update(cx, |s, cx| {
                                        s.open = false;
                                        cx.notify();
                                    })
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .w(px(14.))
                                        .h(px(19.))
                                        .when(Some(i) == picked, |d| {
                                            d.child(icon(Icon::Check, 14., theme::accent()))
                                        }),
                                )
                                .child(crate::a11y::text(o.label.clone()))
                                .a11y({
                                    let n = Node::new(Role::Option)
                                        .selected(Some(i) == picked)
                                        .attr("data-value", o.value.clone())
                                        .attr("id", format!("{list_id}-{i}"));
                                    if disabled {
                                        n.attr("aria-disabled", "true")
                                    } else {
                                        n
                                    }
                                })
                        },
                    ))
                    .a11y(Node::new(Role::ListBox).attr("id", list_id.clone())),
            )
        });
        button.children(list).a11y(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Vec<SelectOption> {
        vec![
            SelectOption::new("a", "Apple"),
            SelectOption::new("b", "Banana").disabled(),
            SelectOption::new("c", "Cherry"),
            SelectOption::new("c2", "Cranberry"),
        ]
    }

    #[test]
    fn steps_skip_what_cant_be_picked() {
        let o = options();
        assert_eq!(step(&o, 0, 1), 2);
        assert_eq!(step(&o, 2, -1), 0);
        assert_eq!(step(&o, 3, 1), 3);
        assert_eq!(step(&o, -1, 1), 0);
        assert_eq!(step(&o, 4, -1), 3);
    }
}

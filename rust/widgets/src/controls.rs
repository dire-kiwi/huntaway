//! controls.tsx: `Button`, `IconButton`, `MenuButton`, `Input` and `Textarea` (their look: typing is G1.2's
//! `TextField`), `Field`, `Toggle`, `ToggleField`, `Kbd`, `OpenLinkBar`; and the browser's own checkbox, which the web
//! UI's forms use with `accent-accent`.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, IntoElement, ParentElement,
    RenderOnce, SharedString, Stateful, Styled, Window, div, prelude::*, px, rgb,
};
use smallvec::SmallVec;

use crate::a11y::{A11yExt as _, Node, Role};
use crate::help::Help;
use crate::text::{TextStyles, sized_text};
use crate::theme::{self, tw, white};
use crate::{Icon, icon};

pub type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
/// What a switch or a checkbox calls with its new state.
pub type ChangeHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// `Button`'s `variant`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    Primary,
    #[default]
    Secondary,
    Ghost,
    Danger,
}

/// `Button`'s `size`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Size {
    Sm,
    #[default]
    Md,
}

/// The ring a focused control shows when the keyboard moved the focus there (a browser's `:focus-visible` outline).
pub fn focus_ring<E: Styled>(el: E) -> E {
    el.shadow(vec![theme::ring(theme::alpha(theme::accent(), 0.6), 2.)])
}

/// A button: `variant` primary (the accent), secondary (raised, bordered), ghost (bare) or danger (red), `size` sm or
/// md. Its children are its content: [`Button::icon`] puts an icon before them in the button's text colour.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    variant: Variant,
    size: Size,
    disabled: bool,
    full_width: bool,
    icon: Option<(Icon, f32)>,
    children: SmallVec<[AnyElement; 2]>,
    label: Option<SharedString>,
    on_click: Option<ClickHandler>,
    tooltip: Option<SharedString>,
    /// Attributes of the page's `<button>` the accessibility mirror's has too (`type="submit"`).
    attrs: Vec<(SharedString, SharedString)>,
    /// Its accessible name where its words (or icon) don't say it (`aria-label`).
    aria_label: Option<SharedString>,
    /// A secondary button's border in amber: what it says is due (`border-st-attention/40`).
    due: bool,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            variant: Variant::default(),
            size: Size::default(),
            disabled: false,
            full_width: false,
            icon: None,
            children: SmallVec::new(),
            label: None,
            on_click: None,
            tooltip: None,
            attrs: Vec::new(),
            aria_label: None,
            due: false,
        }
    }

    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }
    pub fn primary(self) -> Self {
        self.variant(Variant::Primary)
    }
    pub fn ghost(self) -> Self {
        self.variant(Variant::Ghost)
    }
    pub fn danger(self) -> Self {
        self.variant(Variant::Danger)
    }
    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }
    pub fn small(self) -> Self {
        self.size(Size::Sm)
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// `w-full`.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }
    /// With an amber border (a reminder that has come round).
    pub fn due(mut self, due: bool) -> Self {
        self.due = due;
        self
    }
    pub fn icon(mut self, icon: Icon, size: f32) -> Self {
        self.icon = Some((icon, size));
        self
    }
    /// Its text, after its icon and children, in a box as wide as Chromium makes it ([`sized_text`]).
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
    /// Its `aria-label`.
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }
    /// The `title`: shown as a tooltip.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.tooltip = Some(title.into());
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    /// An attribute of the page's `<button>` (`type="submit"`), for the accessibility mirror.
    pub fn a11y_attr(
        mut self,
        name: impl Into<SharedString>,
        value: impl Into<SharedString>,
    ) -> Self {
        self.attrs.push((name.into(), value.into()));
        self
    }

    /// The text colour at rest and under the pointer.
    fn colors(&self) -> (Hsla, Hsla) {
        match self.variant {
            Variant::Primary => (rgb(0xffffff).into(), rgb(0xffffff).into()),
            Variant::Secondary => (theme::fg().into(), theme::fg().into()),
            Variant::Ghost => (theme::muted().into(), theme::fg().into()),
            Variant::Danger => (tw::red_300().into(), tw::red_300().into()),
        }
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let narrow = crate::narrow(window);
        let (color, hover_color) = self.colors();
        let group = SharedString::from(format!("button-{}", self.id));
        let base =
            div()
                .id(self.id)
                .group(group.clone())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(px(6.))
                .medium()
                .whitespace_nowrap()
                .text_color(color)
                .when(self.full_width, |d| d.w_full())
                .map(|d| match (self.size, narrow) {
                    (Size::Sm, false) => d.h(px(28.)).px(px(10.)).text_tw_xs(),
                    (Size::Sm, true) => d.h(px(36.)).px(px(10.)).text_tw_xs(),
                    (Size::Md, false) => d.h(px(32.)).px(px(12.)).text_px(13.),
                    (Size::Md, true) => d.h(px(40.)).px(px(12.)).text_px(13.),
                })
                .map(|d| match self.variant {
                    Variant::Primary => d.bg(theme::accent_strong()),
                    Variant::Secondary => d.bg(theme::raised()).border_1().border_color(match self
                        .due
                    {
                        true => theme::alpha(theme::status(crate::Status::NeedsAttention), 0.4),
                        false => theme::line().into(),
                    }),
                    Variant::Ghost => d,
                    Variant::Danger => d
                        .bg(theme::alpha(tw::red_500(), 0.1))
                        .border_1()
                        .border_color(theme::alpha(tw::red_500(), 0.25)),
                });
        let base = if self.disabled {
            base.opacity(0.5)
        } else {
            base.tab_index(0)
                .focus_visible(focus_ring)
                .hover(move |s| match self.variant {
                    Variant::Primary => s.bg(theme::accent()),
                    Variant::Secondary => s.border_color(theme::line_strong()).bg(rgb(0x22222c)),
                    Variant::Ghost => s.text_color(hover_color).bg(white(0.05)),
                    Variant::Danger => s.bg(theme::alpha(tw::red_500(), 0.2)),
                })
                .when_some(self.on_click, |d, f| {
                    d.on_click(move |e, w, cx| f(e, w, cx))
                })
        };
        let node = Node::new(Role::Button).disabled(self.disabled);
        let node = match &self.tooltip {
            Some(t) => node.title(t.clone()),
            None => node,
        };
        // The label is the button's own text, as a `<button>Done</button>`'s is (a check's `button:text-is('Done')`
        // matches the element whose own text it is, not one round a `<span>` of it).
        let mut node = match &self.label {
            Some(l) => node.text(l.clone()),
            None => node,
        };
        for (k, v) in &self.attrs {
            node = node.attr(k.clone(), v.clone());
        }
        let node = match self.aria_label.clone() {
            Some(l) => node.name(l),
            None => node,
        };
        base.when_some(self.tooltip, |d, t| d.tooltip(crate::tooltip::text(t)))
            .when_some(self.icon, |d, (i, size)| {
                d.child(
                    icon(i, size, color)
                        .group_hover(group.clone(), move |s| s.text_color(hover_color)),
                )
            })
            .children(self.children)
            .when_some(self.label, |d, label| {
                let size = if self.size == Size::Sm { 12. } else { 13. };
                let w =
                    crate::text::text_width(window, &label, theme::SANS, size, FontWeight::NORMAL);
                d.child(
                    div()
                        .flex_none()
                        .w(w + px(0.001))
                        .whitespace_nowrap()
                        .child(label),
                )
            })
            .a11y(node)
    }
}

/// A square button with an icon in it, muted until hovered (`IconButton`): 28px, 36px in the narrow layout.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    icon_size: f32,
    disabled: bool,
    active: bool,
    tint: Option<gpui::Rgba>,
    filled: Option<&'static str>,
    pressed: Option<bool>,
    label: Option<SharedString>,
    title: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: Icon, icon_size: f32) -> Self {
        Self {
            id: id.into(),
            icon,
            icon_size,
            disabled: false,
            active: false,
            tint: None,
            filled: None,
            pressed: None,
            label: None,
            title: None,
            on_click: None,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Drawn as hovered (its menu or popover is open).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
    /// Its icon in `color`, hovered or not (`<Paperclip className="text-accent" />`).
    pub fn tint(mut self, color: Option<gpui::Rgba>) -> Self {
        self.tint = color;
        self
    }
    /// A filled icon (an asset's path) in its place: a star that's on (`fill="currentColor"`).
    pub fn filled(mut self, icon: Option<&'static str>) -> Self {
        self.filled = icon;
        self
    }
    /// `aria-pressed`, apart from how it looks.
    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = Some(pressed);
        self
    }
    /// An `aria-label` of its own, where its `title` says less.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
    /// The `title` (and `aria-label`).
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let size = if crate::narrow(window) { 36. } else { 28. };
        let group = SharedString::from(format!("icon-button-{}", self.id));
        let lit = self.active && !self.disabled;
        let base = div()
            .id(self.id)
            .group(group.clone())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(6.))
            .when(lit, |d| d.bg(white(0.05)))
            .when_some(self.label.clone().or_else(|| self.title.clone()), |d, t| {
                d.aria_label(t)
            })
            .child({
                let color = self
                    .tint
                    .unwrap_or_else(|| if lit { theme::fg() } else { theme::muted() });
                match self.filled {
                    Some(path) => crate::asset_icon(path, self.icon_size, color),
                    None => icon(self.icon, self.icon_size, color),
                }
                .when(!self.disabled && self.tint.is_none(), |s| {
                    s.group_hover(group.clone(), |s| s.text_color(theme::fg()))
                })
            });
        let base = if self.disabled {
            base.opacity(0.4)
        } else {
            base.tab_index(0)
                .focus_visible(focus_ring)
                .hover(|s| s.bg(white(0.05)))
                .when_some(self.on_click, |d, f| {
                    d.on_click(move |e, w, cx| f(e, w, cx))
                })
        };
        let mut node = Node::new(Role::Button)
            .disabled(self.disabled)
            .pressed(self.pressed.unwrap_or(self.active));
        if let Some(t) = &self.title {
            node = node.name(t.clone()).title(t.clone());
        }
        if let Some(l) = self.label {
            node = node.name(l);
        }
        base.when_some(self.title, |d, t| d.tooltip(crate::tooltip::text(t)))
            .a11y(node)
    }
}

/// Opens the sidebar's drawer, at the start of a page's header in the narrow layout; nothing otherwise (`MenuButton`).
#[derive(IntoElement)]
pub struct MenuButton {
    on_click: ClickHandler,
}

impl MenuButton {
    pub fn new(on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            on_click: Rc::new(on_click),
        }
    }
}

impl RenderOnce for MenuButton {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let narrow = crate::narrow(window);
        let f = self.on_click;
        div().when(narrow, |d| {
            d.ml(px(-6.)).flex_none().child(
                IconButton::new("menu-button", Icon::Menu, 18.)
                    .title("Menu")
                    .on_click(move |e, w, cx| f(e, w, cx)),
            )
        })
    }
}

/// A keyboard key, as `<Kbd>` draws it.
pub fn kbd(window: &Window, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .border_color(theme::line())
        .bg(theme::raised())
        .px(px(4.))
        .mono()
        .text_px(10.)
        .text_color(theme::muted())
        .child(sized_text(
            window,
            text,
            theme::MONO,
            10.,
            FontWeight::NORMAL,
        ))
}

/// How the submit shortcut is written on this platform (`SUBMIT_KEYS`).
pub fn submit_keys() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘↵"
    } else {
        "Ctrl+Enter"
    }
}

/// The box of a text field (`Input`'s classes): 32px tall, bordered, on the panel; with the accent's border and ring
/// while `focused`. `Textarea` is the same with `py-2` and no height.
pub fn field_box(focused: bool) -> Div {
    div()
        .w_full()
        .rounded(px(6.))
        .border_1()
        .border_color(if focused {
            theme::alpha(theme::accent(), 0.6)
        } else {
            theme::line().into()
        })
        .bg(theme::panel())
        .px(px(10.))
        .text_px(13.)
        .text_color(theme::fg())
        .when(focused, |d| {
            d.shadow(vec![theme::ring(theme::alpha(theme::accent(), 0.15), 2.)])
        })
}

/// An `<Input>` showing `value`, or its `placeholder` in the faint colour while it's empty. (Typing in it is
/// huntaway-editor's `TextInput`'s; this is its look, for what only shows a value.)
pub fn input(value: &str, placeholder: &str, focused: bool) -> Div {
    field_box(focused)
        .h(px(32.))
        .flex()
        .items_center()
        .overflow_hidden()
        .child(if value.is_empty() {
            div()
                .text_color(theme::faint())
                .child(crate::a11y::text(SharedString::from(
                    placeholder.to_string(),
                )))
        } else {
            div()
                .whitespace_nowrap()
                .child(crate::a11y::text(SharedString::from(value.to_string())))
        })
}

/// A `<Textarea>` showing `value` (or its placeholder), `rows` lines tall.
pub fn textarea(value: &str, placeholder: &str, rows: usize, focused: bool) -> Div {
    field_box(focused)
        .py(px(8.))
        // A textarea's height is its rows of text and its padding, its border included.
        .h(px(rows as f32 * 19.5 + 16. + 2.))
        .child(if value.is_empty() {
            div()
                .text_color(theme::faint())
                .child(crate::a11y::text(SharedString::from(
                    placeholder.to_string(),
                )))
        } else {
            div().child(crate::a11y::text(SharedString::from(value.to_string())))
        })
}

/// A labelled control (`Field`): the label over it, a `hint` line under it, or its `help` behind a ? beside the label.
#[derive(IntoElement)]
pub struct Field {
    label: SharedString,
    hint: Option<AnyElement>,
    help: Option<Help>,
    children: SmallVec<[AnyElement; 2]>,
}

impl Field {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            hint: None,
            help: None,
            children: SmallVec::new(),
        }
    }
    pub fn hint(mut self, hint: impl IntoElement) -> Self {
        self.hint = Some(hint.into_any_element());
        self
    }
    /// Its help, behind a ? beside the label: a [`Help`] for this field.
    pub fn help(mut self, help: Help) -> Self {
        self.help = Some(help);
        self
    }
}

impl ParentElement for Field {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

impl RenderOnce for Field {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let width =
            crate::text::text_width(window, &self.label, theme::SANS, 12., FontWeight::NORMAL);
        let label = sized_text(window, self.label, theme::SANS, 12., FontWeight::NORMAL)
            .text_tw_xs()
            .medium()
            .text_color(theme::muted());
        let hint = self
            .hint
            .map(|h| div().text_tw_xs().text_color(theme::faint()).child(h));
        let Some(help) = self.help else {
            return div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(label)
                .children(self.children)
                .children(hint)
                .a11y(Node::new(Role::Label))
                .into_any_element();
        };
        // The ? is beside the label's text but not in the `<label>` (which would name it): laid over the first row.
        div()
            .relative()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().flex().items_center().min_h(px(16.)).child(label))
                    .children(self.children)
                    .children(hint)
                    .a11y(Node::new(Role::Label)),
            )
            .child(div().absolute().top_0().left(width + px(6.)).child(help))
            .into_any_element()
    }
}

/// A switch (`Toggle`): a pill with a knob, the accent when on, and its label after it.
#[derive(IntoElement)]
pub struct Toggle {
    id: ElementId,
    checked: bool,
    label: AnyElement,
    /// Its words, when its label is text: the switch's accessible name (the mirror's text of its `<button>`).
    name: Option<SharedString>,
    on_change: Option<ChangeHandler>,
}

/// What a [`Toggle`]'s label (or a [`crate::modal::Modal`]'s title) can be: text, which also names it for the
/// accessibility mirror, or an element of the caller's.
pub trait IntoLabel {
    fn into_label(self) -> (AnyElement, Option<SharedString>);
}

impl IntoLabel for &str {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        SharedString::from(self.to_string()).into_label()
    }
}

impl IntoLabel for String {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        SharedString::from(self).into_label()
    }
}

impl IntoLabel for &String {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        self.as_str().into_label()
    }
}

impl IntoLabel for SharedString {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        (self.clone().into_any_element(), Some(self))
    }
}

impl IntoLabel for gpui::Div {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        (self.into_any_element(), None)
    }
}

impl IntoLabel for AnyElement {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        (self, None)
    }
}

impl IntoLabel for gpui::Stateful<gpui::Div> {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        (self.into_any_element(), None)
    }
}

impl IntoLabel for crate::a11y::Semantic {
    fn into_label(self) -> (AnyElement, Option<SharedString>) {
        (self.into_any_element(), None)
    }
}

impl Toggle {
    pub fn new(id: impl Into<ElementId>, checked: bool, label: impl IntoLabel) -> Self {
        let (label, name) = label.into_label();
        Self {
            id: id.into(),
            checked,
            label,
            name,
            on_change: None,
        }
    }
    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let checked = self.checked;
        div()
            .id(self.id)
            .tab_index(0)
            .role(gpui::Role::Switch)
            .aria_toggled(if checked {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .focus_visible(focus_ring)
            .flex()
            .items_center()
            .gap(px(10.))
            .text_px(13.)
            .text_color(theme::fg())
            .when_some(self.on_change, |d, f| {
                d.on_click(move |_, w, cx| f(!checked, w, cx))
            })
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h(px(18.))
                    .w(px(32.))
                    .rounded_full()
                    .bg(if checked {
                        theme::accent_strong()
                    } else {
                        theme::line_strong()
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(2.))
                            .left(px(if checked { 16. } else { 2. }))
                            .size(px(14.))
                            .rounded_full()
                            .bg(rgb(0xffffff)),
                    ),
            )
            // A `<button>`'s words: they wrap where the row is too narrow for them (a phone), each line centred.
            .child(div().min_w_0().text_center().child(self.label))
            .a11y(Node::new(Role::Switch).checked(checked).map_text(self.name))
    }
}

/// A switch with a ? after its label, for what it turns on (`ToggleField`).
pub fn toggle_field(toggle: Toggle, help: Help) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(toggle)
        .child(help)
}

/// The browser's checkbox in a dark page with `accent-color: var(--color-accent)` (`<input type="checkbox"
/// className="accent-accent">`): 13px (no margin: Tailwind's preflight takes the browser's off), a rounded square
/// bordered in grey, filled with the accent and ticked when checked. Its label is the caller's.
#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    checked: bool,
    disabled: bool,
    on_change: Option<ChangeHandler>,
}

impl Checkbox {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            disabled: false,
            on_change: None,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_change(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let checked = self.checked;
        div()
            .id(self.id)
            .role(gpui::Role::CheckBox)
            .aria_toggled(if checked {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .flex_none()
            .size(px(13.))
            .rounded(px(2.))
            .flex()
            .items_center()
            .justify_center()
            .when(self.disabled, |d| d.opacity(0.5))
            .map(|d| {
                if checked {
                    // Chromium's tick (assets/icons/checkbox-check.svg), in its grey.
                    d.bg(theme::accent()).child(crate::asset_icon(
                        "icons/checkbox-check.svg",
                        13.,
                        rgb(0x3b3b3b),
                    ))
                } else {
                    d.border_1().border_color(rgb(0x858585)).bg(rgb(0x3b3b3b))
                }
            })
            .when(!self.disabled, |d| {
                d.tab_index(0)
                    .focus_visible(focus_ring)
                    .when_some(self.on_change, |d, f| {
                        d.on_click(move |_, w, cx| f(!checked, w, cx))
                    })
            })
            .a11y(
                Node::new(Role::Checkbox)
                    .checked(checked)
                    .disabled(self.disabled),
            )
    }
}

/// The bar that asks before opening a link a sandboxed frame wants opened (`OpenLinkBar`): "The `what` opens a
/// link:", the URL, Open and a close button.
pub fn open_link_bar(
    what: &str,
    url: impl Into<SharedString>,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let url = url.into();
    div()
        .id("open-link-bar")
        .role(gpui::Role::Alert)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .bg(theme::alpha(tw::amber_500(), 0.1))
        .px(px(12.))
        .py(px(6.))
        .text_px(12.)
        .text_color(tw::amber_200())
        .child(crate::a11y::open(Node::new(Role::Alert)))
        .child(
            div()
                .flex_none()
                .child(crate::a11y::text(SharedString::from(format!(
                    "The {what} opens a link:"
                )))),
        )
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .mono()
                .text_px(11.5)
                // The React bar's `<code title={url}>`.
                .child(crate::a11y::open(
                    Node::new(Role::Code).title(url.clone()).text(url.clone()),
                ))
                .child(url)
                .child(crate::a11y::close()),
        )
        .child(
            Button::new("open-link")
                .small()
                .label("Open")
                .on_click(on_open),
        )
        .child(
            IconButton::new("dismiss-link", Icon::X, 13.)
                .title("Don't open it")
                .on_click(on_dismiss),
        )
        .child(crate::a11y::close())
}

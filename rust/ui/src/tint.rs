//! The board's tint (theme.ts, hosts/TintField.tsx): each profile has its own, whose hue the board takes on while it's
//! the active one. Shown here are the active profile's, kept in the browser so the board opens with it before its
//! profiles load (`ia.tint`), and one being picked in a profile's form ([`TintField`]).

use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled,
    Window, div, prelude::*, px,
};
use huntaway_a11y::{A11yExt as _, Node, Request, Role};
use huntaway_client::board::Board;
use huntaway_client::storage::{Store, TINT};
use huntaway_editor::{InputEvent, InputStyle, TextInput};
use huntaway_widgets::controls::Button;
use huntaway_widgets::help::Help;
use huntaway_widgets::text::TextStyles;
use huntaway_widgets::theme::{self, DEFAULT_TINT, Theme};

/// What the board shows: the active profile's tint, and one a form shows while it's picked (`Some(None)`: the stock
/// theme).
#[derive(Default)]
struct Shown {
    profile: Option<String>,
    preview: Option<Option<String>>,
}

impl gpui::Global for Shown {}

/// A colour by its name in index.css (`--color-<name>`), as `#rrggbb`.
pub type Named = (&'static str, String);

/// What the page does with the board's colours (the web build's: its root's `--color-*` and its `theme-color`).
type OnColors = Rc<dyn Fn(&[Named])>;
struct PageColors(OnColors);

impl gpui::Global for PageColors {}

/// Sets what the page does with the board's colours (the web build, at start).
pub fn set_page_colors(cx: &mut App, f: impl Fn(&[Named]) + 'static) {
    cx.set_global(PageColors(Rc::new(f)));
}

/// `v` as a tint: `#rrggbb` in lower case, or none.
fn tint(v: Option<&str>) -> Option<String> {
    v.filter(|v| {
        v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit())
    })
    .map(str::to_ascii_lowercase)
}

/// The tint of the profile named `name` (`profileTint`), whose profiles on every host the board merges: the first of
/// them that has one, the board's own host's first. None while there's no such profile (the board is loading).
pub fn profile_tint(board: &Board, name: &str) -> Option<Option<String>> {
    let mut named: Vec<_> = board.profiles.iter().filter(|p| p.name == name).collect();
    named.sort_by_key(|p| Some(&*p.host_id) != board.local_host_id.as_deref());
    (!named.is_empty()).then(|| named.iter().find_map(|p| tint(p.tint.as_deref())))
}

fn show(cx: &mut App) {
    let shown = cx.default_global::<Shown>();
    let hex = shown.preview.clone().unwrap_or(shown.profile.clone());
    let t = Theme::for_tint(hex.as_deref());
    huntaway_editor::style::colors::set_palette([
        t.bg,
        t.panel,
        t.panel_2,
        t.raised,
        t.line,
        t.line_strong,
        t.fg,
        t.muted,
        t.faint,
        t.accent,
    ]);
    huntaway_markdown::style::set_palette(huntaway_markdown::style::Palette {
        fg: t.fg,
        accent: t.accent,
        faint: t.faint,
        line: t.line,
        line_strong: t.line_strong,
    });
    theme::set_theme(t, cx);
    if let Some(page) = cx.try_global::<PageColors>().map(|p| p.0.clone()) {
        page(&t.colors());
    }
}

/// Shows the active profile's tint (`showProfileTint`), and keeps it for the board's next opening.
pub fn show_profile(hex: Option<String>, store: &Store, cx: &mut App) {
    TINT.set(store, hex.as_deref());
    cx.default_global::<Shown>().profile = hex;
    show(cx);
}

/// Shows `hex` instead while a tint is being picked (`previewTint`), until it's called with none.
pub fn preview(hex: Option<Option<String>>, cx: &mut App) {
    cx.default_global::<Shown>().preview = hex;
    show(cx);
}

/// Shows the tint the board had last, before its profiles load (`setUpTint`).
pub fn set_up(store: &Store, cx: &mut App) {
    cx.default_global::<Shown>().profile = tint(TINT.get(store).as_deref());
    show(cx);
}

/// The colours offered where there's no browser's picker to open: round the hues, from strong to soft.
const SWATCHES: [u32; 24] = [
    0xef4444, 0xf97316, 0xf59e0b, 0xeab308, 0x84cc16, 0x22c55e, 0x14b8a6, 0x06b6d4, 0x3b82f6,
    0x7c7cf8, 0xa855f7, 0xec4899, 0xa87272, 0xa88872, 0xa89872, 0xa8a272, 0x92a872, 0x72a882,
    0x72a8a2, 0x729ca8, 0x7288a8, 0x7c7ca8, 0x9272a8, 0xa87290,
];

/// A colour was picked, or the stock theme.
pub struct Picked;

/// A profile's tint in its form (hosts/TintField.tsx). The board shows the colour picked here while the form is open,
/// then the active profile's again. The web build's swatch is the browser's own colour input, as the React page's is
/// (its picker opens over the canvas); elsewhere it opens a row of colours and a field for any other.
pub struct TintField {
    value: Option<String>,
    picked: bool,
    open: bool,
    other: Entity<TextInput>,
}

impl EventEmitter<Picked> for TintField {}

impl TintField {
    pub fn new(value: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let other = cx.new(|cx| {
            let mut style = InputStyle::field();
            style.font_family = theme::MONO.into();
            style.font_size = px(12.);
            style.height = Some(px(28.));
            TextInput::new(window, cx)
                .with_style(style)
                .with_label("Another colour")
                .with_placeholder("#rrggbb")
        });
        cx.subscribe(&other, |t, input, e: &InputEvent, cx| {
            if *e == InputEvent::Changed
                && let Some(c) = tint(Some(input.read(cx).text().trim()))
            {
                t.pick(Some(c), cx);
            }
        })
        .detach();
        // The form went, saved or not: the board is the active profile's again.
        cx.on_release(|_, cx| preview(None, cx)).detach();
        Self {
            value,
            picked: false,
            open: false,
            other,
        }
    }

    /// What was picked: none while nothing was, so the profile's own stays.
    pub fn picked(&self) -> Option<Option<String>> {
        self.picked.then(|| self.value.clone())
    }

    fn pick(&mut self, value: Option<String>, cx: &mut Context<Self>) {
        self.value = value;
        self.picked = true;
        preview(Some(self.value.clone()), cx);
        cx.emit(Picked);
        cx.notify();
    }
}

impl Render for TintField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let shown = self.value.clone().unwrap_or_else(|| DEFAULT_TINT.into());
        let color = u32::from_str_radix(&shown[1..], 16).map_or(gpui::rgb(0x7c7cf8), gpui::rgb);
        let swatch = div()
            .id("tint-colour")
            .h(px(28.))
            .w(px(40.))
            .cursor_pointer()
            .rounded(px(6.))
            .border_1()
            .border_color(theme::line())
            .bg(theme::panel())
            .p(px(2.))
            // Chromium's swatch inside a colour input: 2px in from the sides, 5px from the top and bottom.
            .child(
                div()
                    .size_full()
                    .px(px(2.))
                    .py(px(5.))
                    .child(div().size_full().bg(color)),
            )
            .when(!cfg!(target_family = "wasm"), |d| {
                d.on_click(cx.listener(|t, _, _, cx| {
                    t.open = !t.open;
                    cx.notify();
                }))
            })
            .a11y(
                Node::new(Role::ColorInput)
                    .name("Tint colour")
                    .value(shown)
                    .handler(move |r, _, cx| {
                        if let Request::SetValue { text, .. } = r
                            && let Some(c) = tint(Some(text))
                        {
                            this.update(cx, |t, cx| t.pick(Some(c), cx)).ok();
                        }
                    }),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_tw_xs()
                            .medium()
                            .text_color(theme::muted())
                            .child(huntaway_a11y::text("Theme tint")),
                    )
                    .child(Help::new("help-tint", "Theme tint").child(div().child(
                        huntaway_a11y::text("The board takes on this colour's hue while this profile is the one in the sidebar, in every browser."),
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_px(12.5)
                            .text_color(theme::fg())
                            .child(swatch)
                            .child(div().mono().text_px(12.).child(huntaway_a11y::text(
                                self.value.clone().unwrap_or_else(|| "Stock theme".into()),
                            ))),
                    )
                    .child(
                        Button::new("reset-tint")
                            .small()
                            .disabled(self.value.is_none())
                            .label("Reset to stock theme")
                            .on_click(cx.listener(|t, _, _, cx| t.pick(None, cx))),
                    ),
            )
            .when(self.open, |d| {
                d.child(
                    div()
                        .w(px(298.))
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(SWATCHES.iter().map(|c| {
                            let c = *c;
                            div()
                                .id(("tint-swatch", c))
                                .size(px(19.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .bg(gpui::rgb(c))
                                .on_click(cx.listener(move |t, _, _, cx| {
                                    t.pick(Some(format!("#{c:06x}")), cx)
                                }))
                        }))
                        .child(div().w(px(120.)).child(self.other.clone())),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tint_is_a_colour_in_lower_case() {
        assert_eq!(tint(Some("#22C55E")).as_deref(), Some("#22c55e"));
        assert_eq!(tint(Some("22c55e")), None);
        assert_eq!(tint(Some("#22c55")), None);
        assert_eq!(tint(Some("#22c5ég")), None);
        assert_eq!(tint(None), None);
    }

    #[gpui::test]
    fn a_tint_being_picked_shows_until_its_form_goes(cx: &mut gpui::TestAppContext) {
        let store = Store::memory();
        let accent = || theme::theme().accent;
        let of = |hex| Theme::for_tint(Some(hex)).accent;
        cx.update(|cx| show_profile(Some("#22c55e".into()), &store, cx));
        assert_eq!(accent(), of("#22c55e"));
        assert_eq!(TINT.get(&store).as_deref(), Some("#22c55e"));
        cx.update(|cx| preview(Some(Some("#ef4444".into())), cx));
        assert_eq!(accent(), of("#ef4444"));
        assert_eq!(huntaway_editor::style::colors::accent(), of("#ef4444"));
        cx.update(|cx| preview(Some(None), cx));
        assert_eq!(accent(), Theme::stock().accent);
        cx.update(|cx| preview(None, cx));
        assert_eq!(accent(), of("#22c55e"));
        // The next opening has it before its profiles load.
        cx.update(|cx| show_profile(None, &Store::memory(), cx));
        cx.update(|cx| set_up(&store, cx));
        assert_eq!(accent(), of("#22c55e"));
    }
}
